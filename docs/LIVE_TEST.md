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
