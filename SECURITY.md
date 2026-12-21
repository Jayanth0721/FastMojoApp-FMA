# Security Policy

FastMojoApp processes files locally on your device. Keeping local streams, LAN transfers, and vaults safe is a core priority.

## Supported Versions

| Version | Supported |
| :--- | :--- |
| `3.2.x` (latest) | ✅ Yes |
| `< 3.2.0` | ❌ No (please upgrade to latest) |

## Reporting a Vulnerability

**Please do not open a public GitHub issue for security vulnerabilities.**

Instead, report privately through GitHub Security Advisories:

- https://github.com/Jayanth0721/FastMojoApp-FMA/security/advisories/new

Include as much detail as possible:
1. Affected platform/target (`Windows Desktop`, `Windows Rust Core Beta`, `Android APK`, or `Web/LAN`).
2. Steps or proof-of-concept to reproduce the issue.
3. Potential impact (e.g., path traversal, LAN auth bypass, XSS, arbitrary code execution).

We aim to acknowledge reports within **72 hours** and ship a verified fix in the next patch release.

## Verifying Release Authenticity

Every release published via GitHub Actions includes:
- **`SHA256SUMS.txt`** alongside release binaries (`FastMojoApp-Setup.exe`, `FastMojoApp-Setup-Rust-Beta.exe`, `.zip`, `.apk`)
- **GitHub Artifact Build Provenance Attestation** verifiable with `gh attestation verify <file> -R Jayanth0721/FastMojoApp-FMA`

## Code Signing Policy (SignPath Foundation)

Free code signing is provided by [SignPath.io](https://signpath.io), using a certificate issued by the [SignPath Foundation](https://signpath.org) when `SIGNPATH_ORGANIZATION_ID` and `SIGNPATH_API_TOKEN` are configured in GitHub Actions.

- **Committers / Authors / Reviewers / Approvers:** Repository maintainer [`Jayanth0721`](https://github.com/Jayanth0721)
- **Signing Policy:** Automated builds run exclusively on GitHub-hosted runners (`.github/workflows/release.yml`) from tagged releases; signed Windows installers are never produced from local developer machines without CI origin verification.
- **Privacy Note:** FastMojoApp performs zero telemetry or background phone-home requests and does not transmit user files off-device unless explicitly initiated by the user (e.g., LAN Cast or Update Check).
