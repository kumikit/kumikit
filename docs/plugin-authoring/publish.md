# Signing and publishing

1. **Choose a publisher name**: lowercase letters, digits and dashes, not `kumikit`,
   `test` or `local`, nor confusable with them. Change every id from `local.<name>` to
   `<publisher>.<name>` (and the `requires.core` entries and method names that use it).
2. **Make a key once**, outside any repository: `kumikit plugin keygen --name <publisher>`.
   It prints the public key (`ed25519:…`). Keep the private key file secret and backed up:
   it is what proves later versions are yours, and the registry refuses a changed key. In
   CI, put the PEM in a secret and pass it as `KUMIKIT_SIGNING_KEY` with
   `kumikit plugin pack package --sign`.
3. **Pack signed**: `kumikit plugin pack package --key <key file>` (the templates'
   `build.sh` does it with `KUMIKIT_KEY=<key file> ./build.sh`). Check it with
   `kumikit plugin verify <file.kkp>`.
4. **Release it**: upload the `.kkp` where it stays at the same URL forever, for example as
   a GitHub release asset. A published version never changes; publish a new version
   instead.
5. **Write the registry entry**:

   ```sh
   kumikit plugin registry-entry <id>-<version>.kkp --url <release asset url> \
     --github <your GitHub login> --out <registry checkout>
   ```

   It reads the signed package, writes `publishers/<publisher>.toml` (your key and the
   GitHub logins that may change your files) and `plugins/<publisher>/<name>.toml` (the
   metadata and a `[[versions]]` entry with the URL, SHA-256, `api` and permissions copied
   from the manifest), adding the version when the files exist, and checks the result.
6. **Open a pull request** on the registry with those files. The registry's CI downloads
   the package and checks its hash, signature, manifest and copied fields, the key, and
   that the id is not confusable with another. The official registry
   (`github.com/kumikit/registry`) accepts only publishers marked `early = true` until
   Kumikit 1.0 (`--early`). Anyone can run their own registry with the same layout; users
   add it with `kumikit plugin registry add <index url>`.

Users then install with `kumikit plugin add <publisher>.<name>`, see who signed it, and get
updates with `kumikit plugin update`.
