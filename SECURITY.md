# Security Policy

## Supported versions

Becy follows semantic versioning. Security fixes are made on the latest stable
release line.

| Version | Supported |
| --- | --- |
| 1.x | Yes |
| < 1.0 | No |

Development builds from the default branch may contain fixes that are not in a
release yet. Use a tagged release for normal work.

## Reporting a vulnerability

**Do not open a public issue for a security problem.**

Report it privately through GitHub:

1. Open the repository's **Security** tab.
2. Choose **Report a vulnerability**.
3. Describe the problem and how to reproduce it.

This creates a private security advisory that only the maintainers can read. If
the Security tab is not available yet, contact the maintainer through the
repository owner's GitHub profile and ask for a private channel. Do not include
exploit details in a public message.

### What to include

- The Becy version and the platform (macOS, Windows, or Linux).
- The component: editor, player, asset importer, MCP server, plugin loader, or
  build pipeline.
- Clear reproduction steps or a proof of concept.
- The impact you think the problem has.
- Any known mitigation.

Do not attach private project files or credentials. Reduce the report to the
smallest test case you can.

## Response goals

These are goals, not a service-level agreement:

- Acknowledge a report within 3 business days.
- Give an initial assessment within 10 business days.
- Keep you informed while a fix is prepared.
- Credit you in the advisory if you want credit.

The project is maintained by a small team, so a complex report can take longer.

## Disclosure policy

The maintainers coordinate disclosure with the reporter. The usual goal is to
publish an advisory and a fixed release within 90 days of the report. If a fix
takes longer, the maintainers will explain why and agree on a new date. Please
do not publish details before an advisory is ready.

## Scope

In scope:

- The editor and player binaries.
- The asset import pipeline, including glTF, image, and audio files.
- The MCP server and its bridge.
- The plugin installer and build steps.
- The release packaging scripts.
- Authentication and trust boundaries in the editor's local services.

Out of scope:

- Bugs that need a modified local build or an attacker who already controls the
  user's account.
- Denial of service from a deliberately huge project file.
- Vulnerabilities in third-party crates or assets with no Becy-specific impact.
  Report those upstream, and tell us if Becy must update.
- The security of a project's own game code.

## Safe harbor

We will not take legal action against a researcher who:

- Reports in good faith through the private channel.
- Avoids privacy violations, data loss, and service disruption.
- Gives the maintainers a reasonable time to fix the problem before disclosure.

## Dependencies and third-party notices

Becy uses open-source Rust crates and third-party assets. Their licenses and
attributions are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
A vulnerability in a dependency is still useful to
report; we will coordinate the update and the upstream report.

## Secrets

The repository must not contain API keys, signing identities, notarization
profiles, or personal tokens. If you find a secret in the repository, report it
privately. The maintainers will revoke it and remove it from history.
