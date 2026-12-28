// NTLM against Windows' own, as an Exchange that turned Basic off signs in: IIS with Windows Authentication only.
// It serves no EWS, so getting past its 401 is the pass. For one run by hand (docs/LIVE_TEST.md):
//   SSL_CERT_FILE=ca.pem SIRONA_NTLM_URL=https://…:9443/EWS/Exchange.asmx SIRONA_NTLM_USER=ntlmtest \
//   SIRONA_NTLM_DOMAIN=WS2022-CORE SIRONA_NTLM_PASS=… cargo test -p sm-ews --test windows_ntlm -- --ignored --nocapture
use sm_core::{Error, MailBackend};
use sm_ews::{EwsBackend, EwsSettings};

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

async fn sign_in(username: &str, password: &str) -> sm_core::Result<Vec<sm_core::Folder>> {
    let mut backend =
        EwsBackend::new(EwsSettings { url: var("SIRONA_NTLM_URL"), username: username.into(), mailbox: None });
    backend.set_secret(password.into());
    backend.folders().await
}

#[tokio::test]
#[ignore]
async fn windows_lets_ntlm_in_and_keeps_a_wrong_password_out() {
    let (user, password) = (var("SIRONA_NTLM_USER"), var("SIRONA_NTLM_PASS"));
    let domain_user = format!("{}\\{user}", var("SIRONA_NTLM_DOMAIN"));
    for name in [user.as_str(), domain_user.as_str()] {
        let got = sign_in(name, &password).await;
        println!("{name}: {got:?}");
        assert!(!matches!(got, Err(Error::Auth(_))), "{name} was refused: {got:?}");
    }
    let wrong = sign_in(&user, "not the password").await;
    println!("wrong password: {wrong:?}");
    assert!(matches!(wrong, Err(Error::Auth(_))), "a wrong password got in: {wrong:?}");
}
