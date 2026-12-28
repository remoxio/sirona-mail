// The request to an OpenAI-compatible model server.
use std::time::Duration;

// Local models on a laptop can take minutes for a long mail.
const WAIT: Duration = Duration::from_secs(300);

// The server's chat models, or why it gave none.
pub async fn models(endpoint: &str, key: Option<String>) -> Result<Vec<String>, String> {
    if !sm_core::ai::allowed(endpoint) {
        return Err(sm_core::t!("ai.not_allowed"));
    }
    let client =
        reqwest::Client::builder().timeout(Duration::from_secs(15)).build().map_err(|error| error.to_string())?;
    let mut request = client.get(format!("{}/models", endpoint.trim().trim_end_matches('/')));
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        // Anthropic lists models only with its own headers.
        request = request.bearer_auth(&key).header("x-api-key", key).header("anthropic-version", "2023-06-01");
    }
    let answer = request.send().await.map_err(|error| error.to_string())?;
    let status = answer.status();
    let text = answer.text().await.map_err(|error| error.to_string())?;
    match status.is_success() {
        true => Ok(sm_core::ai::models(&text)),
        false => {
            Err(sm_core::ai::answer(&text).err().map_or(status.to_string(), |reason| format!("{status}: {reason}")))
        }
    }
}

pub async fn ask(endpoint: &str, key: Option<String>, body: String) -> Result<String, String> {
    if !sm_core::ai::allowed(endpoint) {
        return Err(sm_core::t!("ai.not_allowed"));
    }
    let client = reqwest::Client::builder().timeout(WAIT).build().map_err(|error| error.to_string())?;
    let url = format!("{}/chat/completions", endpoint.trim().trim_end_matches('/'));
    let mut request = client.post(url).header("content-type", "application/json").body(body);
    if let Some(key) = key.filter(|key| !key.is_empty()) {
        request = request.bearer_auth(key);
    }
    let answer = request.send().await.map_err(|error| error.to_string())?;
    let status = answer.status();
    let text = answer.text().await.map_err(|error| error.to_string())?;
    match sm_core::ai::answer(&text) {
        Ok(answer) if status.is_success() => Ok(answer),
        Ok(_) => Err(status.to_string()),
        Err(reason) if status.is_success() => Err(reason),
        Err(reason) => Err(format!("{status}: {reason}")),
    }
}
