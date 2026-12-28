// A real IMAP server that limits, cuts, stalls and restarts its connections; a folder's list must come back
// whole or as an error, never short or empty. For one run by hand against Dovecot in Docker (docs/LIVE_TEST.md):
//   SSL_CERT_FILE=ca.pem SIRONA_STRESS_PORT=19993 SIRONA_STRESS_PASS=… SIRONA_STRESS_CONTAINER=sirona-dovecot \
//   cargo test -p sm-imap --test stress -- --ignored --nocapture
use std::process::Command;
use std::time::Duration;

use sm_core::{FolderChange, MailBackend};
use sm_imap::{ImapBackend, ImapSettings};

const MESSAGES: usize = 120;
const USER: &str = "stress@sirona.test";

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn backend() -> ImapBackend {
    let port = var("SIRONA_STRESS_PORT").parse().expect("a port");
    let settings =
        ImapSettings { host: "127.0.0.1".into(), port, tls: true, username: USER.into(), oauth: false, root: None };
    let mut backend = ImapBackend::new(settings);
    backend.set_secret(var("SIRONA_STRESS_PASS"));
    backend
}

fn docker(args: &[&str]) {
    let done = Command::new("docker").args(args).output().expect("docker runs");
    assert!(done.status.success(), "docker {args:?}: {}", String::from_utf8_lossy(&done.stderr));
}

fn kick() {
    docker(&["exec", &var("SIRONA_STRESS_CONTAINER"), "doveadm", "kick", USER]);
}

// Whole, or an error; a short list is the bug this guards against.
fn whole(step: &str, listed: sm_core::Result<Vec<sm_core::MessageSummary>>) -> bool {
    match listed {
        Ok(list) => {
            assert_eq!(
                list.len(),
                MESSAGES,
                "{step}: {} of {MESSAGES} messages, as if the folder were smaller",
                list.len()
            );
            println!("PASS {step}: all {MESSAGES}");
            true
        }
        Err(error) => {
            println!("PASS {step}: an error, not a short list: {error}");
            false
        }
    }
}

#[test]
#[ignore]
fn a_folder_is_listed_whole_or_not_at_all() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let mut main = backend();
        let folder = format!("Stress {}", std::process::id());
        main.change_folder(&FolderChange::Create { parent: None, name: folder.clone() }).await.unwrap();
        let mails: Vec<Vec<u8>> = (0..MESSAGES)
            .map(|at| format!("From: a@x.com\r\nTo: {USER}\r\nSubject: Mail {at}\r\nMessage-ID: <{at}.{}@stress>\r\nDate: Tue, 22 Dec 2026 10:00:00 +0100\r\n\r\nBody {at}.\r\n", std::process::id()).into_bytes())
            .collect();
        main.import(&folder, &mails).await.unwrap();
        assert!(whole("filled", main.messages(&folder, 500).await));

        // Every connection the server allows held elsewhere: the next sign-in is refused.
        let mut holders = Vec::new();
        // The main connection is the third.
        for _ in 0..2 {
            let mut holder = backend();
            holder.folders().await.unwrap();
            holders.push(holder);
        }
        let mut late = backend();
        assert!(!whole("over the connection limit", late.messages(&folder, 500).await), "the server let a fourth in");
        drop(holders);
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(whole("after the others closed", late.messages(&folder, 500).await));

        kick();
        assert!(whole("cut while idle", main.messages(&folder, 500).await), "no new connection after the cut");
        assert!(whole("and once more", main.messages(&folder, 500).await));

        for delay in [5, 20, 50, 100, 200] {
            let cut = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(delay));
                kick();
            });
            main.folders().await.ok();
            whole(&format!("cut {delay} ms into a fetch"), main.messages(&folder, 500).await);
            cut.join().unwrap();
        }

        let container = var("SIRONA_STRESS_CONTAINER");
        let stall = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            docker(&["pause", &container]);
            std::thread::sleep(Duration::from_secs(3));
            docker(&["unpause", &container]);
        });
        whole("stalled for 3 s", main.messages(&folder, 500).await);
        stall.join().unwrap();

        docker(&["restart", &var("SIRONA_STRESS_CONTAINER")]);
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(whole("after a restart", main.messages(&folder, 500).await));

        main.change_folder(&FolderChange::Delete { id: folder }).await.unwrap();
    });
}
