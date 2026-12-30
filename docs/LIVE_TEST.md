# Testing against a real server

`crates/sm-engine/tests/live.rs` runs every backend function (IMAP and SMTP,
EWS mail, calendar, tasks, contacts, availability, automatic replies,
invitations answered by a second user, CalDAV and CardDAV with groups) against
a running server and prints PASS, FAIL or SKIP for each step. It is ignored in
normal test runs.

## grommunio in Docker

From [gromox-container](https://github.com/grommunio/gromox-container), in a
folder outside this repository:

- `var.local.env`: `FQDN=mail.sirona.test`, `DOMAIN=sirona.test`, random
  `ADMIN_PASS`, `MYSQL_PASS`, `MYSQL_ROOT_PASS`; `SSL_INSTALL_TYPE=3` with
  `SSL_BUNDLE=/etc/grommunio-common/ssl/own/fullchain.pem` and
  `SSL_KEY=/etc/grommunio-common/ssl/own/privkey.pem`.
- A throwaway CA and a certificate for `localhost` and `127.0.0.1` in
  `certs/` (`openssl req -x509 …`, then a server certificate signed by it), so
  the system's trust store stays as it is.
- `docker-compose.override.yml`: the MariaDB passwords, `restart: "no"`,
  `./certs:/etc/grommunio-common/ssl/own:ro,z` on gromox-core, and its ports
  as `ports: !override` bound to `127.0.0.1` (IMAPS 18993, SMTPS 18465,
  HTTPS 18443).
- `.env`: `COMPOSE_FILE=docker-compose.yml:docker-compose.registry.yml:docker-compose.override.yml`,
  then `docker compose pull && docker compose up -d`, and wait for healthy.

Two users, with the rights IMAP, SMTP and DAV need (a new user has none of
them), then the services restarted, as grommunio-dav keeps the old rights:

```sh
docker exec gromox-core grommunio-admin domain create -u 10 sirona.test
docker exec gromox-core grommunio-admin user create ada@sirona.test
echo "$PASS" | docker exec -i gromox-core grommunio-admin passwd --password-stdin ada@sirona.test
docker exec gromox-core grommunio-admin user modify --pop3-imap true --smtp true --privWeb true --privDav true --privEas true ada@sirona.test
# the same for bob@sirona.test
docker exec gromox-core supervisorctl restart gromox-zcore gromox-http php-fpm
```

## Running it

```sh
SSL_CERT_FILE=certs/ca.pem SIRONA_LIVE_HOST=127.0.0.1 \
SIRONA_LIVE_USER=ada@sirona.test SIRONA_LIVE_PASS=… SIRONA_LIVE_PEER=bob@sirona.test SIRONA_LIVE_PEER_PASS=… \
cargo test -p sm-engine --test live -- --ignored --nocapture
```

`SIRONA_LIVE_IMAP_PORT`, `SIRONA_LIVE_SMTP_PORT` and `SIRONA_LIVE_HTTPS_PORT`
point it at other ports. grommunio offers no ManageSieve, so IMAP's automatic
reply is skipped there.

## Microsoft's Exchange

Exchange Server SE on a Windows Server, the domain controller of its own test
forest (`Install-ADDSForest`), Mailbox role from the ISO with its prerequisites
(Visual C++ 2012, 2013 and 14 runtimes, IIS URL Rewrite, UCMA from the ISO's
`UCMARedist`), run as a domain user in Schema and Enterprise Admins. Then:

- Exchange SE refuses mail to the reserved `.test` names (RFC 2606): an
  accepted domain such as `sirona.lan`, made default, the email address policy
  and the users' UPN suffix on it.
- Two mailboxes; the user gets FullAccess and Send As on the peer.
- A certificate naming the server's IP address, for IIS, SMTP, IMAP and POP
  (`New-SelfSignedCertificate` with an `IPAddress=` SAN, then
  `Enable-ExchangeCertificate`); its PEM is what `SSL_CERT_FILE` names.
- IMAP4 started and set to start with Windows; `Set-ImapSettings -LoginType PlainTextLogin`.

EWS stays as Exchange sets it up: Basic off, so the test signs in by NTLM;
`Set-WebServicesVirtualDirectory -ExtendedProtectionTokenChecking Require`
makes it check the TLS channel binding too.

The test first asks Autodiscover for the user's address, so the certificate
also names `autodiscover.<mail domain>` and the server's FQDN, and those
resolve to the server: an `/etc/hosts` line, or a private one for the run:
`unshare --user --map-root-user --mount sh -c 'mount --bind hosts /etc/hosts && cargo test …'`.

Kerberos is tried when the server is named by its host name
(`SIRONA_LIVE_HOST=<server FQDN>`); for a computer outside the domain, a
config naming the realm and an empty ticket cache, so the password gets the ticket:

```sh
printf '[libdefaults]\n default_realm = SIRONA.TEST\n[realms]\n SIRONA.TEST = {\n  kdc = <ip>\n }\n' > krb5.conf
KRB5_CONFIG=krb5.conf KRB5CCNAME=FILE:./ccache SIRONA_LIVE_HOST=ws2022-core.sirona.test … cargo test …
```

A fallback prints "EWS: Kerberos not used (why); NTLM instead"; the Security
log's event 4624 shows each sign-in's package.

```sh
SSL_CERT_FILE=exchange.pem SIRONA_LIVE_SERVER=exchange SIRONA_LIVE_HOST=<ip> \
SIRONA_LIVE_IMAP_PORT=993 SIRONA_LIVE_SMTP_PORT=587 SIRONA_LIVE_HTTPS_PORT=443 \
SIRONA_LIVE_USER=ada@sirona.lan SIRONA_LIVE_PASS=… SIRONA_LIVE_PEER=bob@sirona.lan SIRONA_LIVE_PEER_PASS=… \
cargo test -p sm-engine --test live -- --ignored --nocapture
```

`SIRONA_LIVE_SERVER=exchange` leaves out CalDAV and CardDAV, which Exchange has
not; SMTP on 587 is STARTTLS. Exchange's IMAP ends every part with a CRLF,
which stays in an attachment sent unencoded.

## IMAP under stress: Dovecot in Docker

`crates/sm-imap/tests/stress.rs` fills a folder with 120 messages, then has the
server refuse a connection over its limit, cut the connection while idle and at
several points into a fetch, stall for three seconds and restart. Each time the
list must come back whole or as an error, never short or empty.

```sh
# ssl/tls.crt (full chain) and ssl/tls.key: the throwaway certificate above
printf 'protocol imap {\n  mail_max_userip_connections = 3\n}\n' > limits.conf
docker run -d --rm --name sirona-dovecot -p 127.0.0.1:19993:31993 -e USER_PASSWORD="$PASS" \
    -v "$PWD/ssl:/etc/dovecot/ssl:ro,z" -v "$PWD/limits.conf:/etc/dovecot/conf.d/zz-limits.conf:ro,z" \
    dovecot/dovecot:latest-dev
SSL_CERT_FILE=certs/ca.pem SIRONA_STRESS_PORT=19993 SIRONA_STRESS_PASS="$PASS" SIRONA_STRESS_CONTAINER=sirona-dovecot \
    cargo test -p sm-imap --test stress -- --ignored --nocapture
```

Any user name signs in with `USER_PASSWORD`; the test uses `stress@sirona.test`.

## NTLM against Windows

`crates/sm-ews/tests/windows_ntlm.rs` signs in to IIS with Windows Authentication
only (Negotiate and NTLM, as Exchange offers them when Basic is off), as `user`
and as `DOMAIN\user`, and checks that a wrong password is refused. IIS serves no
EWS, so getting past its 401 is the pass. On a Windows Server, in a separate site
so other sites stay as they are:

```powershell
Install-WindowsFeature Web-Server, Web-Windows-Auth
New-LocalUser ntlmtest -Password (Read-Host -AsSecureString) -PasswordNeverExpires
New-Item C:\sirona-ntlm\EWS -ItemType Directory; Set-Content C:\sirona-ntlm\EWS\Exchange.asmx ok
New-Website -Name sirona-ntlm -PhysicalPath C:\sirona-ntlm -Port 9443 -Ssl
Set-WebConfigurationProperty -PSPath IIS:\ -Location sirona-ntlm -Filter /system.webServer/security/authentication/anonymousAuthentication -Name enabled -Value $false
Set-WebConfigurationProperty -PSPath IIS:\ -Location sirona-ntlm -Filter /system.webServer/security/authentication/windowsAuthentication -Name enabled -Value $true
$cert = New-SelfSignedCertificate -Subject "CN=$env:COMPUTERNAME" -TextExtension @("2.5.29.17={text}IPAddress=$ip&DNS=$env:COMPUTERNAME") -CertStoreLocation Cert:\LocalMachine\My
(Get-WebBinding -Name sirona-ntlm -Protocol https).AddSslCertificate($cert.Thumbprint, "My")
New-NetFirewallRule -Name SironaNtlmTest -DisplayName "Sirona Mail NTLM test" -Direction Inbound -Protocol TCP -LocalPort 9443 -Action Allow
```

The certificate, base64 between PEM lines, is what `SSL_CERT_FILE` names. The
Security log's event 4624 shows each sign-in as NTLM V2.
