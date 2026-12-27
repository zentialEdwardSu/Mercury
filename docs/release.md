# Publishing Mercury

A branch push runs the [lint workflow](../.github/workflows/lint.yml). It runs Ruff, Oxlint, ktlint, C syntax and warning checks, ShellCheck, rustfmt and Clippy. Rust checks cover the main workspace and the separate Tauri and Kindle export manifests. Branch pushes have read-only permissions and do not run tests, create packages or publish releases.

A stable version tag such as `v1.2.0` starts the [release workflow](../.github/workflows/release.yml) in [zentialEdwardSu/Mercury](https://github.com/zentialEdwardSu/Mercury). The tag supplies one version for all three apps. Minor and patch numbers must be below 1000. The Android version code is `major × 1,000,000 + minor × 1,000 + patch` and must be between 1 and 2,100,000,000.

Before tagging, push the SDK commit and pin its full Git SHA in `core/Cargo.toml`, `client/src-tauri/Cargo.toml` and `kindle/agent/Cargo.toml`. Refresh both Cargo lockfiles. Native builds use the SDK checkout that Cargo resolves for the target.

## Keep development builds separate

The ordinary local build commands always produce **Mercury Dev**. The app displays `0.0.1-dev`, including when optimizations are enabled. Development builds use their own installation and state and can coexist with Mercury.

| Command | Development artifact | Installation identity |
| --- | --- | --- |
| `python build.py windows` | `Mercury-Dev-Windows-x64-0.0.1-dev.zip` | `Mercury-Dev.exe`, file and product version `0.0.1-dev` |
| `python build.py android` | `Mercury-Dev-Android-universal-0.0.1-dev.apk` | `io.peerconnection.mercury.dev`, version code 1 |
| `python build.py android --arm64` | `Mercury-Dev-Android-arm64-0.0.1-dev.apk` | Same development Android ID and local debug signer |
| `python build.py kindle` | `mercury-dev_0.0.1_kindlehf.kpkg` | KPM ID `mercury-dev`, numeric version `[0, 0, 1]` |

The Android JVM namespace remains `io.peerconnection.mercury` in both builds. The release app uses that name as its application ID and includes the permission to request APK installation. The dev app uses the separate ID above and omits that permission.

Only `python build.py release <version>` and the Release workflow select the distribution identity. The command-line tool clears any inherited `MERCURY_DISTRIBUTION` setting so a regular local package cannot accidentally use production identifiers.

## Configure Android signing once

Use a dedicated, long-lived Android app signing key. Keep a secure backup of the keystore, alias and passwords outside GitHub. If a device already has a debug-signed APK with the production ID, Android blocks installation of a differently signed release over that copy. Mercury does not uninstall another copy or erase user data. See [Android's signing guidance](https://developer.android.com/studio/publish/app-signing).

Set up the GitHub Actions environment `release` for the repository. Restrict deployments to version tags and limit who can create or change those tags. Set the following values under that environment.

| Name | Type | Value |
| --- | --- | --- |
| `MERCURY_ANDROID_KEYSTORE_BASE64` | Secret | The complete JKS or PKCS12 file encoded as one Base64 line |
| `MERCURY_ANDROID_KEY_ALIAS` | Secret | The release key alias |
| `MERCURY_ANDROID_STORE_PASSWORD` | Secret | The keystore password |
| `MERCURY_ANDROID_KEY_PASSWORD` | Secret | The signing key password, often the same as the store password for PKCS12 |
| `MERCURY_ANDROID_CERT_SHA256` | Variable | The release certificate's SHA-256 fingerprint in hex, with or without colons |

To obtain the fingerprint, run `keytool -list -v -keystore <path> -alias <alias>` and read the SHA256 entry. Encode the keystore locally and transfer it directly to the secret store. Keep the encoded value out of logs and Git.

The platform jobs never receive those secrets. A separate signing job checks the three input files, signs the optimized ARM64 APK with Android SDK `apksigner` using a temporary keystore and checks the package ID, version, ABI, JNI entry points and certificate fingerprint. A missing credential, debug certificate or wrong signer blocks release. Only the publishing job has write access to repository contents.

## Prepare a release

Use English [Conventional Commits](https://www.conventionalcommits.org/) subjects such as `fix(android): restore interrupted downloads`. Use `!` or a `BREAKING CHANGE` footer for incompatible changes. A squash subject ending in `(#123)` links to the pull request.

Write the scope and summary in plain ASCII English. The template omits non-ASCII scopes and replaces non-ASCII summaries, including Chinese text or emoji, with “See the linked commit for details.” The category, breaking-change flag and commit link remain. This check does not detect the language of ASCII text or translate commits.

The [git-cliff template](../cliff.toml) groups changes and links commits, following [mise's configuration](https://github.com/jdx/mise/blob/f1cbb04117797e67cc96271cb7a0715722f67c97/cliff.toml) and [Atuin's release tooling](https://github.com/atuinsh/atuin/blob/main/scripts/release.sh#L247-L282). The first release includes all reachable commits. Subsequent releases compare the highest already published stable version with the new tag. Drafts, prereleases and tags from failed builds do not split the changelog.

For a local preview from the repository root with git-cliff 2.10.1, supply the last published version as the start of the range. Omit the range for the first release.

```sh
git-cliff --no-exec --strip all --tag v1.2.0 -- v1.1.14..HEAD
```

On Windows, `python build.py release 1.2.0 --dry-run` lists planned version edits. For a complete local package, install the [Windows, Android and Kindle prerequisites](../README.md#build-all-three-packages-on-windows), set the five signing values as process environment variables and run `python build.py release 1.2.0`. The script stages signed packages under `dist/1.2.0/` and restores the original source versions after building. Only CI adds release notes and publishes the final files.

## Test the parallel build

Run **Actions → Release → Run workflow** on `main` or use `gh workflow run release.yml --ref main`. This builds the current application version on all three runners and populates dependency caches. A manual run skips artifact uploads, signing and publication. It can run alongside a tag release.

Windows x64 builds on Windows. Android ARM64 and Kindle HF build on separate Linux runners. Each job installs its own Rust target. The jobs cache Rust dependencies separately from lint, and the client builds also cache npm downloads. Android caches Gradle dependencies and wrappers. Changes to the compiler or dependencies can require recompilation.

## Publish one version

Tag the intended commit after its branch checks pass. The new version must be higher than the previous published version and include that release's history.

```sh
git tag -a v1.2.0 -m "Mercury 1.2.0"
git push origin v1.2.0
```

The three builds run in parallel. On a tag push each runner uploads its package for one day. A clean Windows runner collects the packages, signs the APK and assembles the release. A separate Linux job exercises the KPM installation and upgrade hooks, verifies the staged checksums, generates the English release notes and uploads these seven files to a draft. The release body and `CHANGELOG.md` contain the same text.

| Example file | Purpose |
| --- | --- |
| `Mercury-Windows-x64-1.2.0.zip` | Windows portable and installed copies |
| `Mercury-Android-arm64-1.2.0.apk` | Signed Android app |
| `mercury_1.2.0_kindlehf.kpkg` | Kindle Scribe package |
| `Mercury-1.2.0-All.zip` | All three installers |
| `manifest.v2.json` | KPM repository index with a version-specific package URL |
| `CHANGELOG.md` | English notes for this release |
| `SHA256SUMS.txt` | SHA-256 hashes for the other six assets |

Before publishing, the job checks the remote tag, uploaded file names, sizes and GitHub SHA-256 digests. Only a complete draft becomes the latest release. The [KPM source](https://github.com/zentialEdwardSu/Mercury/releases/latest/download/manifest.v2.json) follows the latest release automatically. Its single artifact points to the exact versioned package. Add this source after the first release.

## Recover from failures

For a transient runner failure, use **Re-run failed jobs** while the successful jobs' artifacts are still available. If only signing fails, retry after correcting the signing configuration. Once the input artifacts expire, rerun the entire workflow.

A failed build or signing step leaves the previous stable release in place. Correct the cause before retrying. If upload or validation fails after a draft was created, inspect the draft and its tag before retrying. The workflow refuses to overwrite an existing release or draft. Keep the previous release intact and use a new version tag for code changes. Never repoint a published tag.

HTTPS and SHA-256 detect download corruption. The updater trusts GitHub as the source of both the packages and their hashes. If both are replaced together, the hashes alone cannot establish publisher identity. Android also enforces the APK signing identity.
