SHA-256 digests of the release backend binaries, one file per release version (`v<version>.sha256`).

`install.sh` accepts a downloaded release binary only when its digest matches the entry in the file for the version in `backend/Cargo.toml`. If no digest file exists for that version or architecture, or if the download fails, it falls back to building from source with `cargo build --release --locked`. If a downloaded binary does not match the pinned digest, `install.sh` exits with an error and does not install it.

The files here are populated from the binaries built and attested by `.github/workflows/release-binaries.yml`. You can verify any release binary's build provenance with:

```bash
gh attestation verify omamail-x86_64-linux -R reav4nn/omamail
```
