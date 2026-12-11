# Eliminating Windows Defender, SmartScreen, macOS Gatekeeper & Play Protect Warnings

Modern OS security gates (**Windows SmartScreen**, **macOS Gatekeeper**, **Android Play Protect**) do **not** trust unsigned executables downloaded from the internet — regardless of how clean the code is. No legitimate software can (or should) bypass OS protection; instead, Kestrel implements every industry-standard trust mechanism so users install with **zero warnings and zero disabled protection**.

---

## 1. Built-In Anti-False-Positive Hygiene (Already Enabled)
- **Clean Windows PE Metadata & `asInvoker` Manifest:** Every Windows `.exe` (`kestrel-desktop.exe`, `kestrel-agent.exe`, `kestrel-quicksupport.exe`) embeds official `ProductName`, `FileDescription`, `CompanyName`, and non-elevated `asInvoker` manifests via `winresource` (`build.rs`).
- **Zero Packers / Zero Obfuscators:** Pure Rust LTO binaries (`0.67–4.4 MB`) with no UPX packing (which triggers AV heuristics).
- **Direct Executable Downloads First:** `/help/:token` serves `KestrelQuickSupport.exe` directly over HTTPS (avoiding `.cmd`-dropper heuristics once uploaded to `/bins`).

---

## 2. Windows — Zero SmartScreen Warnings (Choose Either Path)

### Option A: Microsoft Store (`MSIX`) — **Easiest & Cheapest (~$19 one-time, FREE Microsoft Signing)**
1. Register an individual developer account on [Microsoft Partner Center](https://partner.microsoft.com/dashboard).
2. Update `Identity Name` & `Publisher` in `packaging/msix/AppxManifest.xml`.
3. Pack with `packaging/msix/build-msix.ps1` and submit `KestrelDesktop.msix` to Microsoft Store.
4. Microsoft signs the package with its own EV certificate automatically → **zero SmartScreen popups on every Windows 10/11 PC, even in S Mode**.

### Option B: Direct Signed `.exe` (`KestrelSetup-x64.exe` & `KestrelQuickSupport.exe`)
Use **SignPath.io** (free for open-source GitHub repositories) or **Microsoft Azure Trusted Signing** (~$9.99/mo):
1. Add GitHub repo secrets:
   - `WINDOWS_SIGN_CERT_B64` (base64 `.pfx` code-signing cert)
   - `WINDOWS_SIGN_CERT_PASS` (cert password)
2. `.github/workflows/release-apps.yml` automatically runs Authenticode SHA-256 timestamped signing (`signtool.exe`) on every `.exe` and `KestrelSetup-x64.exe`!
3. *(Optional first release)* Submit the signed installer once to [Microsoft Security Intelligence](https://www.microsoft.com/en-us/wdsi/filesubmission) as a software developer to accelerate Defender cloud reputation.

---

## 3. macOS — Zero Gatekeeper Warnings
Add your Apple Developer ID certificate & App Store Connect API key to GitHub Secrets and sign + notarize `Kestrel-macOS.dmg` via `codesign --options runtime` + `xcrun notarytool submit --wait` + `xcrun stapler staple`.

---

## 4. Android — Zero Play Protect Warnings
1. Generate a permanent release keystore once:
   ```bash
   keytool -genkey -v -keystore kestrel-release.jks -keyalg RSA -keysize 2048 -validity 10000 -alias kestrel
   ```
2. Add `ANDROID_KEYSTORE_B64`, `ANDROID_KEYSTORE_PASS`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASS` to GitHub Secrets.
3. Upload `kestrel-android.aab` (built automatically by `release-apps.yml`) to **Google Play Console** ($25 one-time) — Play Protect trusts it globally with zero sideload warnings!
