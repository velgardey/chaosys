# Install the desktop CLI

Sign in to GitHub and open [Desktop packages](https://github.com/velgardey/chaosys/actions/workflows/packages.yml). Choose a successful run on `main` for a commit you trust. Under **Artifacts**, download the matching package.

| Computer | Artifact |
| --- | --- |
| Mac with Apple silicon | `chaosys-macos-arm64` |
| Mac with Intel processor | `chaosys-macos-x64` |
| Windows x64 | `chaosys-windows-x64` |
| Linux x86-64 (built on Ubuntu 24.04) | `chaosys-linux-x64` |

Extract GitHub's outer ZIP into a **new folder** and open a terminal there. Keep the inner archive beside its `.sha256` file. These are development builds without publisher signing or notarization. Checksums detect corruption. They cannot establish who built the package. Follow your organization's security policy if your OS blocks the executable.

## macOS and Linux

Set `package` to your artifact name. Run this in Bash or Zsh. It extracts the CLI and worker together and adds the directory to your current shell's search path.

```sh
package=chaosys-macos-arm64
if [ "$(uname)" = Darwin ]; then
  shasum -a 256 -c "$package.tar.gz.sha256"
else
  sha256sum -c "$package.tar.gz.sha256"
fi &&
  tar -xzf "$package.tar.gz" &&
  export PATH="$PWD/$package:$PATH" &&
  chaosys --version &&
  chaosys help
```

For future sessions, keep the extracted directory in a private location and add its absolute path to `PATH` in your shell profile. Linux needs compatible system libraries, including glibc.

## Windows PowerShell

```powershell
$package = 'chaosys-windows-x64'
$expected = (Get-Content "$package.zip.sha256" -Raw).Split(' ')[0]
if ((Get-FileHash "$package.zip" -Algorithm SHA256).Hash -ne $expected) {
    throw 'Checksum mismatch'
}
Expand-Archive "$package.zip" -DestinationPath . -ErrorAction Stop
$env:Path = "$(Join-Path $PWD $package);$env:Path"
chaosys --version
chaosys help
```

To keep the command available, add the extracted folder containing `chaosys.exe` to your user **Path** in Environment Variables, then open another PowerShell window.

## Use the bundled worker

Run `chaosys discover` in a project directory to inspect its Compose files offline. For live checks, start a trusted local Docker Engine with Compose v2 or Docker Desktop in Linux container mode. Confirm that `docker info` and `docker compose version` work. Use a disposable project and synthetic data.

Keep `worker.tar` and `worker.tar.sha256` beside the executable. When none of the four bundled tags exist, `chaosys doctor`, `chaosys run` and `chaosys test` can load them from the package. With a partial installation, automatic loading stops to protect existing tags. Your application's own images and build dependencies may still need network access.

To preload the bundle or replace older images after an upgrade, run `chaosys bootstrap`. This sets local tags for `chaosys-cli:local`, `chaosys-storefront:local`, `chaosys-example-pricing:local` and `chaosys-stock:local`.

## Try the included storefront

In the same terminal, starting from the directory where you verified the archive, run the following commands. The four images are included so the example can run offline.

```sh
cd "$package/example"
chaosys bootstrap
chaosys plan
chaosys test
```

**Expect the first test to fail** with exit code 1. The storefront still returns HTTP 200 during the pricing outage, but loses the price. Stock should stay available. In `example/compose.yaml` change `FALLBACK: 'off'` to `FALLBACK: 'on'`, save and run `chaosys test` again. Expect a PASS with the price preserved at 10000 cents. Run `chaosys report` to inspect the latest result.

See the [onboarding guide](https://github.com/velgardey/chaosys/blob/main/docs/onboarding.md) to check your own application.
