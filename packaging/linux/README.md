# The Linux release

Built in Spark Commander's build images (its `packaging/linux/Dockerfile` and
`Dockerfile.qt`): Ubuntu 20.04, so the program needs glibc 2.31 at most and
runs on Debian 11, Ubuntu 20.04, RHEL 9 and every distribution since.

```sh
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/src/target/cargo -e CARGO_TARGET_DIR=/src/target/ubuntu \
    -v "$PWD:/src" -w /src sparkcommander-build cargo build --release --locked -p sm-app
H=$(ls -d target/cargo/git/checkouts/gpui-helper-*/*/desktop-look/helpers | head -1)
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/src" -w /src sparkcommander-qt \
    sh -c "$H/build.sh gtk target/ubuntu/release; $H/build.sh qt target/ubuntu/release; $H/build.sh adw target/ubuntu/release"
BIN=target/ubuntu/release packaging/linux/package.sh
```

The GTK helper also builds in `sparkcommander-build`. Check the program with
`objdump -T target/ubuntu/release/sironamail | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1`.

`package.sh` leaves in `target/release` the folder
`sirona-mail-<version>-linux-<arch>`, its tar.gz and `SHA256SUMS`. Put the
tar.gz and `SHA256SUMS` on the GitHub release (tag `v<version>`): the app's
updater looks for exactly those two files, checks the archive against the
list, and puts the folder's files in place of its own. Unpacked where its user
can write (say `~/.local/opt/sirona-mail`), it updates itself; in a folder the
system owns, the updater says so.
