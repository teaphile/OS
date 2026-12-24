# Security policy

Ferrite is a research preview. It is not hardened, its packages and updates are not signed, and its boot chain is not verified. [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md) lists what it does and does not protect, and the known gaps in order of severity.

## Reporting a vulnerability

Please do not open a public issue for a security problem.

1. Use **Security → Report a vulnerability** on this repository (GitHub's private advisory form).
2. If that form is not available, open an issue that says only that you have a security report and asks for a private channel. Put no details in the public issue.

Include:

- the commit or release (`release/ferrite-0.1.0-x86_64.iso` and its `SHA256SUMS`),
- how you reached the problem (boot menu, desktop, `osctl`, `pkg`, network, or a file you could write to),
- what you expected and what happened, and
- a reproduction if you have one. A QEMU command line or a `tests/` gate is ideal.

## What to expect

This is a small project with no paid maintainers, so there is no fixed response time. Reports are read, reproduced where possible, and recorded in `docs/KNOWN_ISSUES.md` or fixed on the working branch. You will be told the outcome, and you may ask to be credited.

## Scope

In scope: privilege escalation, authentication bypass (lock screen, `sudo`, installer), unauthorised IPC, package or update integrity, and anything that lets a local user read another user's files.

Out of scope, because they are documented limits: the live password `live`, the unauthenticated recovery shell, the lack of signatures, and the absence of a firewall. Reports about them are welcome as hardening ideas, but they are already listed in the threat model.
