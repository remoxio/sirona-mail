// Rules kept on the server as Sieve (RFC 5228), changed over ManageSieve (RFC 5804).
// Only one script runs, often the server's web filters, so ours is a marked block in it.

use std::time::Duration;

use base64::Engine;
use sm_core::{AutoReply, Error, Result, Rule, other};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::{ImapSettings, Stream, tls};

const PORT: u16 = 4190;
const WAIT: Duration = Duration::from_secs(6);
const OWN_SCRIPT: &str = "sironamail";
const BEGIN: &str = "# Sirona Mail rules: begin";
const END: &str = "# Sirona Mail rules: end";
const RULE: &str = "# rule ";
const REQUIRE: &str = r#"require ["fileinto", "imap4flags"]; # Sirona Mail"#;
const AWAY_BEGIN: &str = "# Sirona Mail automatic reply: begin";
const AWAY_END: &str = "# Sirona Mail automatic reply: end";
const AWAY: &str = "# reply ";
const AWAY_REQUIRE: &str = r#"require ["vacation", "date", "relational"]; # Sirona Mail automatic reply"#;

pub struct Sieve<S> {
    stream: BufReader<S>,
}

// None: the server has no ManageSieve, or not over TLS.
pub async fn connect(settings: &ImapSettings, password: &str) -> Result<Option<Sieve<Box<dyn Stream>>>> {
    let Ok(Ok(tcp)) = tokio::time::timeout(WAIT, TcpStream::connect((settings.host.as_str(), PORT))).await else {
        return Ok(None);
    };
    let mut plain = Sieve { stream: BufReader::new(tcp) };
    let Ok(Ok(greeting)) = tokio::time::timeout(WAIT, plain.answer()).await else { return Ok(None) };
    if !greeting.0.iter().any(|line| line.eq_ignore_ascii_case("\"STARTTLS\"")) {
        return Ok(None);
    }
    plain.command("STARTTLS").await?;
    let mut sieve = Sieve { stream: BufReader::new(tls(&settings.host, plain.stream.into_inner()).await?) };
    sieve.answer().await?;
    let token = base64::engine::general_purpose::STANDARD.encode(format!("\0{}\0{password}", settings.username));
    sieve.command(&format!("AUTHENTICATE \"PLAIN\" \"{token}\"")).await.map_err(|error| match error {
        Error::Other(reason) => Error::Auth(Some(format!("The rules server did not take the password: {reason}"))),
        error => error,
    })?;
    Ok(Some(sieve))
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

impl<S: AsyncRead + AsyncWrite + Unpin> Sieve<S> {
    // Lines and literals up to OK; NO or BYE is an error.
    async fn answer(&mut self) -> Result<(Vec<String>, Vec<String>)> {
        let (mut lines, mut literals) = (Vec::new(), Vec::new());
        loop {
            let mut line = String::new();
            if self.stream.read_line(&mut line).await.map_err(|error| Error::Offline(error.to_string()))? == 0 {
                return Err(Error::Offline("the rules server closed the connection".into()));
            }
            let line = line.trim_end().to_string();
            let word = line.split([' ', '(']).next().unwrap_or_default().to_ascii_uppercase();
            match word.as_str() {
                "OK" => return Ok((lines, literals)),
                "NO" | "BYE" => return Err(other(line[word.len()..].trim().trim_matches('"').to_string())),
                _ => {}
            }
            let size = line.rsplit_once('{').and_then(|(_, size)| size.strip_suffix('}'));
            if let Some(size) = size.and_then(|size| size.trim_end_matches('+').parse::<usize>().ok()) {
                let mut bytes = vec![0; size];
                self.stream.read_exact(&mut bytes).await.map_err(|error| Error::Offline(error.to_string()))?;
                literals.push(String::from_utf8_lossy(&bytes).into_owned());
            } else {
                lines.push(line);
            }
        }
    }

    async fn command(&mut self, text: &str) -> Result<(Vec<String>, Vec<String>)> {
        let stream = self.stream.get_mut();
        stream.write_all(format!("{text}\r\n").as_bytes()).await.map_err(|error| Error::Offline(error.to_string()))?;
        stream.flush().await.map_err(|error| Error::Offline(error.to_string()))?;
        self.answer().await
    }

    // The running script's name and text, if one runs.
    pub async fn active(&mut self) -> Result<Option<(String, String)>> {
        let (lines, _) = self.command("LISTSCRIPTS").await?;
        let active = lines.iter().find(|line| line.to_ascii_uppercase().ends_with(" ACTIVE"));
        let Some(name) = active.and_then(|line| line.split('"').nth(1)).map(str::to_string) else { return Ok(None) };
        let (_, literals) = self.command(&format!("GETSCRIPT {}", quoted(&name))).await?;
        Ok(Some((name, literals.into_iter().next().unwrap_or_default())))
    }

    pub async fn put(&mut self, name: Option<&str>, script: &str) -> Result<()> {
        let name = name.unwrap_or(OWN_SCRIPT);
        self.command(&format!("PUTSCRIPT {} {{{}+}}\r\n{script}", quoted(name), script.len())).await?;
        self.command(&format!("SETACTIVE {}", quoted(name))).await.map(drop)
    }

    pub async fn logout(mut self) {
        let _ = self.command("LOGOUT").await;
    }
}

// Ours, numbered by place; the script's other rules are not shown.
pub fn rules_in(script: &str) -> Vec<Rule> {
    let block = script.split_once(BEGIN).and_then(|(_, rest)| rest.split_once(END)).map_or("", |(block, _)| block);
    block
        .lines()
        .filter_map(|line| serde_json::from_str::<Rule>(line.trim().strip_prefix(RULE)?).ok())
        .enumerate()
        .map(|(at, rule)| Rule { id: at.to_string(), on: true, ..rule })
        .collect()
}

pub fn auto_reply_in(script: &str) -> AutoReply {
    let block =
        script.split_once(AWAY_BEGIN).and_then(|(_, rest)| rest.split_once(AWAY_END)).map_or("", |(block, _)| block);
    let saved = block.lines().find_map(|line| serde_json::from_str(line.trim().strip_prefix(AWAY)?).ok());
    saved.unwrap_or_default()
}

// Goes after the require lines, ahead of every rule that could stop.
pub fn with_auto_reply(script: &str, reply: &AutoReply) -> Result<String> {
    let kept = match script.split_once(AWAY_BEGIN) {
        Some((before, rest)) => format!("{before}{}", rest.split_once(AWAY_END).map_or("", |(_, after)| after)),
        None => script.to_string(),
    };
    let mut lines: Vec<String> = kept.lines().filter(|line| line.trim() != AWAY_REQUIRE).map(str::to_string).collect();
    let mut block = vec![AWAY_BEGIN.to_string(), format!("{AWAY}{}", serde_json::to_string(reply).map_err(other)?)];
    if reply.on {
        let tests: Vec<String> = [("ge", reply.start), ("lt", reply.end)]
            .into_iter()
            .filter_map(|(compare, ms)| Some((compare, sm_core::dates::utc(ms?)?)))
            .map(|(compare, at)| format!(r#"currentdate :zone "+0000" :value "{compare}" "iso8601" {}"#, quoted(&at)))
            .collect();
        let test = match tests.is_empty() {
            true => "true".to_string(),
            false => format!("allof ({})", tests.join(", ")),
        };
        let subject = Some(reply.subject.trim()).filter(|subject| !subject.is_empty());
        let subject = subject.map(|subject| format!(":subject {} ", quoted(subject))).unwrap_or_default();
        let message = match reply.html.is_empty() {
            true => quoted(reply.text.trim()),
            false => format!(
                ":mime {}",
                quoted(&format!(
                    "Content-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{}",
                    reply.html
                ))
            ),
        };
        block.push(format!("if {test} {{\r\n  vacation {subject}{message};\r\n}}"));
        lines.insert(0, AWAY_REQUIRE.into());
    }
    block.push(AWAY_END.into());
    let at = lines
        .iter()
        .position(|line| !line.trim().is_empty() && !line.trim_start().starts_with("require"))
        .unwrap_or(lines.len());
    lines.insert(at, block.join("\r\n"));
    let written = lines.join("\r\n");
    Ok(format!("{}\r\n", written.trim()))
}

// `script` with our block, and its require line, written anew; `mailbox` names a folder for fileinto.
pub fn with_rules(
    script: &str,
    rules: &[Rule],
    mailbox: impl Fn(&str) -> String,
    trash: Option<&str>,
) -> Result<String> {
    let mut kept = match script.split_once(BEGIN) {
        Some((before, rest)) => format!("{before}{}", rest.split_once(END).map_or("", |(_, after)| after)),
        None => script.to_string(),
    };
    kept = kept.lines().filter(|line| line.trim() != REQUIRE).collect::<Vec<_>>().join("\r\n");
    let kept = kept.trim();
    if rules.is_empty() {
        return Ok(format!("{kept}\r\n"));
    }
    let mut block = vec![BEGIN.to_string()];
    for rule in rules {
        let saved = Rule { id: String::new(), ..rule.clone() };
        block.push(format!("{RULE}{}", serde_json::to_string(&saved).map_err(other)?));
        let mut tests = Vec::new();
        for (header, text) in
            [(r#""from""#, &rule.from), (r#"["to", "cc"]"#, &rule.to), (r#""subject""#, &rule.subject)]
        {
            if !text.trim().is_empty() {
                tests.push(format!("header :contains {header} {}", quoted(text.trim())));
            }
        }
        // As the list guesses it: mixed parts are files beside the text.
        if rule.attachment {
            tests.push(r#"header :contains "content-type" "multipart/mixed""#.into());
        }
        let mut actions = Vec::new();
        if rule.read {
            actions.push(r#"addflag "\\Seen";"#.to_string());
        }
        if rule.flag {
            actions.push(r#"addflag "\\Flagged";"#.to_string());
        }
        let forward = rule.forward.trim();
        if !forward.is_empty() {
            actions.push(format!("redirect {};", quoted(forward)));
        }
        let to = match rule.delete {
            true => Some(trash.ok_or_else(|| other("this account has no Trash folder to delete into"))?),
            false => Some(rule.move_to.as_str()).filter(|to| !to.is_empty()),
        };
        match to {
            Some(to) => actions.push(format!("fileinto {};", quoted(&mailbox(to)))),
            // Redirecting alone would drop the mail here.
            None if !forward.is_empty() => actions.push("keep;".into()),
            None => {}
        }
        actions.push("stop;".into());
        block.push(format!("if allof ({}) {{\r\n  {}\r\n}}", tests.join(", "), actions.join("\r\n  ")));
    }
    block.push(END.into());
    Ok(format!("{REQUIRE}\r\n{kept}\r\n\r\n{}\r\n", block.join("\r\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_automatic_reply_after_the_requires() {
        let theirs = "require \"fileinto\";\r\nif header :contains \"subject\" \"[spam]\" { fileinto \"Junk\"; }\r\n";
        let ruled =
            with_rules(theirs, &[Rule { from: "a@x.com".into(), ..Rule::default() }], |id| id.into(), None).unwrap();
        let reply =
            AutoReply { on: true, subject: "Away".into(), text: "Back on \"Monday\"".into(), ..AutoReply::default() };
        let script = with_auto_reply(&ruled, &reply).unwrap();
        let (vacation, spam) = (script.find("vacation :subject").unwrap(), script.find("[spam]").unwrap());
        assert!(script.starts_with(AWAY_REQUIRE) && vacation < spam, "{script}");
        assert!(script.contains("if true {\r\n  vacation :subject \"Away\" \"Back on \\\"Monday\\\"\";"), "{script}");
        assert_eq!(auto_reply_in(&script), reply);
        assert_eq!(rules_in(&script).len(), 1);
        let off = with_auto_reply(&script, &AutoReply { on: false, ..reply.clone() }).unwrap();
        assert!(!off.contains("vacation ") && !off.contains(AWAY_REQUIRE), "{off}");
        assert_eq!(auto_reply_in(&off).text, reply.text);
        let html = "<b>Back</b>".to_string();
        let dated = with_auto_reply("", &AutoReply { start: Some(1_796_203_800_000), html, ..reply }).unwrap();
        assert!(dated.contains(r#""ge" "iso8601" "2026-12-02T09:30:00+00:00")"#), "{dated}");
        assert!(dated.contains("vacation :subject \"Away\" :mime \"Content-Type: text/html"), "{dated}");
    }

    #[test]
    fn keeps_the_other_rules_and_writes_ours_at_the_end() {
        let theirs = "require \"fileinto\";\r\nif header :contains \"subject\" \"[spam]\" { fileinto \"Junk\"; }\r\n";
        let rules = [
            Rule {
                name: "News".into(),
                from: "news@x.com".into(),
                move_to: "Feeds/A&AOE-".into(),
                read: true,
                ..Rule::default()
            },
            Rule { subject: "say \"hi\"".into(), delete: true, ..Rule::default() },
        ];
        let script = with_rules(theirs, &rules, |id| id.replace("&AOE-", "á"), Some("Trash")).unwrap();
        assert!(script.starts_with(REQUIRE) && script.contains("fileinto \"Junk\""), "{script}");
        assert!(script.contains("if allof (header :contains \"from\" \"news@x.com\") {\r\n  addflag \"\\\\Seen\";\r\n  fileinto \"Feeds/Aá\";\r\n  stop;"), "{script}");
        assert!(script.contains("header :contains \"subject\" \"say \\\"hi\\\"\""), "{script}");
        let read = rules_in(&script);
        assert_eq!(read.len(), 2);
        assert_eq!(read[0], Rule { id: "0".into(), on: true, ..rules[0].clone() });
        let again = with_rules(&script, &read[1..], |id| id.to_string(), Some("Trash")).unwrap();
        assert_eq!(again.matches(REQUIRE).count(), 1);
        assert_eq!(rules_in(&again).len(), 1);
        assert_eq!(with_rules(&again, &[], |id| id.to_string(), None).unwrap(), theirs);
        let forwards = Rule { attachment: true, flag: true, forward: "a@x.org".into(), ..Rule::default() };
        let script = with_rules("", &[forwards], |id| id.to_string(), None).unwrap();
        let expected = "if allof (header :contains \"content-type\" \"multipart/mixed\") {\r\n  addflag \"\\\\Flagged\";\r\n  redirect \"a@x.org\";\r\n  keep;\r\n  stop;";
        assert!(script.contains(expected), "{script}");
    }

    #[tokio::test]
    async fn reads_and_puts_the_running_script() {
        let (client, server) = tokio::io::duplex(4096);
        let served = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            let mut heard = Vec::new();
            let script = "keep;\r\n";
            for answer in [
                "\"old\"\r\n\"main\" ACTIVE\r\nOK\r\n".to_string(),
                format!("{{{}}}\r\n{script}\r\nOK\r\n", script.len()),
                "OK\r\n".into(),
                "OK\r\n".into(),
            ] {
                let mut line = String::new();
                server.read_line(&mut line).await.unwrap();
                if let Some(size) = line.trim_end().strip_suffix("+}").and_then(|line| line.rsplit_once('{')) {
                    let mut body = vec![0; size.1.parse().unwrap()];
                    server.read_exact(&mut body).await.unwrap();
                    line += &String::from_utf8(body).unwrap();
                    server.read_line(&mut String::new()).await.unwrap();
                }
                heard.push(line);
                server.get_mut().write_all(answer.as_bytes()).await.unwrap();
            }
            heard
        });
        let mut sieve = Sieve { stream: BufReader::new(client) };
        assert_eq!(sieve.active().await.unwrap(), Some(("main".into(), "keep;\r\n".into())));
        sieve.put(Some("main"), "stop;").await.unwrap();
        let heard = served.await.unwrap();
        assert_eq!(
            heard,
            ["LISTSCRIPTS\r\n", "GETSCRIPT \"main\"\r\n", "PUTSCRIPT \"main\" {5+}\r\nstop;", "SETACTIVE \"main\"\r\n"]
        );
    }
}
