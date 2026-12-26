---
id: inbox-space-gallery
title: Proposal — a public gallery for spaces
kind: proposal
status: proposal
summary: A public service where a publisher signs in with GitHub and lists signed versions of a space — root and release keys, hybrid signatures, a mirror, CI upload, a person who confirms each version with a passkey, yanks as the only way to end the validity of a version, and the gotchas of each part.
read_when: you are deciding how a space is shared outside one machine, how an author key is rotated or revoked, how CI publishes a space, or how an installed space is updated or stopped
updated: 2026-12-26
depends_on: [feat-workbench-spaces, inbox-dynamic-workspace]
---

# Proposal — a public gallery for spaces

A publisher signs in with GitHub, registers a public key and submits signed versions of a space.
The gallery checks each version. A person confirms it. Then a user can find and install it from
Kubiq.

This proposal replaces "the registry" in section 13 of
[Dynamic workspaces](./dynamic-workspace-proposal.md), which is a static signed index only.

**The name.** In [Spaces](../../features/workbench-spaces.md), "the registry" is the local list of
packages. This document calls the public service **the gallery**.

## 1. Decisions

| # | Decision | State |
|---|---|---|
| 1 | A revoked or stolen key does not make a published version invalid. Only a yank does | Settled |
| 2 | A person confirms each version before the gallery publishes it | Settled |
| 3 | A publisher has one root key, which certifies release keys | Proposed |
| 4 | A signature is a hybrid of Ed25519 and ML-DSA | Proposed |
| 5 | The gallery keeps a mirror of each package | Open, section 13 |
| 6 | The gallery holds public spaces only | Open, section 13 |

## 2. What the tree has

- A package is one `.kubiqspace` file with `SHA256SUMS` and an Ed25519 `SIGNATURE`.
- The signature covers the space id, the version and `SHA256SUMS`.
- The identity of a signed space is its signer and its id. Its data and its consent answers belong
  to that identity.
- A lost or stolen key has no way back (`G658`).
- The user signs and publishes. An agent never signs (`D314`).
- The publish is local. No package comes from a web address.

## 3. Accounts and ownership

- A publisher signs in with GitHub. The gallery stores the numeric account id, not the login.
- A publisher registers at least two passkeys, or one passkey and recovery codes.
- An organisation has members. Each member has a release key of their own.
- The first publisher of a space id owns that id.
- `studio.kubiq.*` is reserved. An id that starts with a domain shows as verified only after a DNS
  check.
- A repository shows as verified only after the publisher proves control of it.

## 4. Keys

**The root key** is the identity of the publisher. It stays offline. It signs certificates for
release keys and for the next root key.

**A release key** signs packages. A publisher can have several, for example one for a laptop and one
for CI. A certificate can limit a release key to some space ids and to an end date.

- Kubiq or the command line makes each key on the machine of the publisher. The gallery receives the
  public key and a signed challenge, and never a private key.
- Each signature has an Ed25519 part and an ML-DSA part. Both must be correct. The identity is a hash
  of both public keys, so nobody can remove one part.
- `SIGNATURE` gets a format 2, which holds the algorithms, the certificate and both signatures.

### Validity

Validity belongs to the version, not to the key.

| Case | Result |
|---|---|
| Published, the key is active | Valid |
| Published, the key is revoked or stolen | Valid |
| The version or the space is yanked | Not valid, for any key |
| New version, the key is revoked | The gallery refuses it |
| Published, the end date of the key passed later | Valid |

### Revocation

1. The publisher revokes a release key.
2. The gallery cancels each pending version that the key signed.
3. The gallery shows each published version that the key signed, with its date and its source.
4. The publisher selects the versions to yank. If the key was stolen, the versions since the given
   date are preselected.

**A stolen root key is different.** The thief can certify new release keys. So the account freezes
and moves to a new root key through account recovery. Published versions stay valid. Clients ask for
each consent again.

**A planned change of the root key** is signed by the old one. It keeps the data and the answers.

## 5. The manifest

One new table, `[links]`, has optional keys: `homepage`, `repository`, `docs`, `issues`,
`changelog`, `keywords` and `screenshots`. `license`, `authors`, `description` and `icon` exist.

The gallery stores `space.toml`, `SHA256SUMS` and `SIGNATURE` of each version. They are small, and the
signature covers them. So a client can verify the manifest and show the permissions before it
downloads the package.

## 6. Where a package comes from

| Source | Accepted |
|---|---|
| A direct upload | Yes |
| An asset of a GitHub release | Yes |
| A public HTTPS address of the publisher | Yes |
| A GitHub Actions artifact | No. It expires and needs a login |
| A repository or its source archive | No. It is not a package, and the gallery does not build |

The gallery fetches the file one time, records its hash and keeps a mirror.

## 7. Publish

1. **Submit.** CI or Kubiq sends the package or its address.
2. **Check.** The gallery verifies the package, the signature, the certificate, the owner, the id and
   the version. A failure stops here.
3. **Pending.** The gallery keeps the exact bytes and tells the publisher. The version is not public.
4. **Confirm or reject.** A person reviews the version and decides.
5. **Published.** The gallery signs a record of the version. The version never changes.

A pending version expires after 7 days.

### What the person sees

- The space, the version and the last published version.
- The changed permissions first, with each new or wider one marked.
- The changed files, and the new or changed libraries.
- Who submitted it: a person, or a repository with its workflow and commit.
- The key that signed it.
- A warning for the first use of a key, a new CI source or a changed repository.

### Rules of the confirmation

- The person confirms on the site of the gallery with a passkey. An API key, a signing key or a link in
  an email never confirms.
- An agent never confirms.
- A confirmation covers one package hash. A new upload replaces the pending version and needs a new
  confirmation.
- The gallery checks the key again at the time of the confirmation.
- **Publish** in Kubiq follows the same path. The local list of packages works without the gallery.

| Action | Confirmation |
|---|---|
| Version with no new permission | One person, with a passkey |
| Version with a new or wider permission | The same, and the person ticks each such permission |
| New root key, transfer, new passkey, recovery | Passkey or recovery proof, a notice to all members and a delay of 72 hours |
| Yank | Passkey, with no delay |
| Organisation | Optional: another person than the one who submitted |

There is no automatic publish. If one comes later, it needs a verified GitHub workflow and a version
with no change of permissions.

## 8. API and CI

- An API key has a scope of spaces and actions, and an end date. The gallery shows it one time and
  stores only a hash.
- An API key has a fixed prefix, so secret scanners can find it.
- GitHub Actions uses OIDC in place of an API key. The gallery ties a space to one repository and one
  workflow.
- An API key or an OIDC token permits a submit. It never replaces the signature or the confirmation.
- The job succeeds with "pending confirmation" and a link. An API call gives the state.

## 9. Install and update

- Kubiq verifies the record of the gallery, the hash and the signature of the publisher.
- **The record is the proof, not the signature alone.** A space from the gallery accepts an update only
  with a record of that exact hash.
- The identity of a space from the gallery is the gallery, the root key and the id. A package from
  elsewhere with the same key has another identity, so it has no data and no answers of the first.
- An update is manual by default. Kubiq shows what changed. An automatic update is an option, waits some
  days and stops at a new permission.
- A link that opens Kubiq shows the page of a space. It never installs one.

### Three ways to withdraw

| Action | New installs | Installed copies |
|---|---|---|
| Deprecate | Permitted, with a warning | Run |
| Yank | Refused | Run, with a warning |
| Yank as unsafe | Refused | Stop at the next check |

The publisher or the gallery can do each one, for one version or for the whole space. The data of the
user stays.

Kubiq shows the age of its last check. When the list of yanks is too old, installed spaces run, and Kubiq
refuses installs and updates.

## 10. Gotchas

### Trust and the sandbox

- **The sandbox is not ready for code from strangers.** The worker is locked completely on Linux only
  (`G654`). A program that a space starts has no OS sandbox (`G660`). Close `G654` before public installs
  on macOS and Windows.
- **Consent covers the permissions, not the code.** An update that asks the same runs with the old
  answers. One bad version can reach each user of the space.
- **A stolen key gives a time window.** A malicious version that was confirmed is valid until a yank. The
  confirmation, the notice for each version and the delay of automatic updates make this window smaller.
- **A valid signature does not mean that a space is safe.** The interface says "signature verified", and
  never "safe".
- **The confirmation does not stop a malicious publisher.** Reports, the unsafe yank and the sandbox do
  that work.
- **A space can write text that an agent follows** (`G659`). A public gallery makes this attack easier.

### Keys and accounts

- **A key from a server proves nothing.** If the gallery makes a key pair, nobody can prove that it kept
  no copy.
- **A stolen GitHub account must not inherit consents.** Recovery gives the account back, and clients ask
  again.
- **GitHub logins can be reused.** Another person can take an old login. The numeric id does not change.
- **A lost passkey stops the publisher.** This is the reason for two passkeys or recovery codes.
- **A signing key in CI is still a secret.** OIDC removes the API key only. Give CI a release key of its
  own, with a limit of spaces and an end date.
- **An agent with access to the environment can submit.** It can read an API key or a key file. The
  confirmation is the wall.
- **ML-DSA signatures are large.** They take a few KB in place of 64 bytes. Check the maturity and the
  audit of the Rust library before the choice.

### Format and compatibility

- **An unknown key in the manifest is an error.** A space with `[links]` needs a higher `api`, and an
  older Kubiq refuses it because of a link. Add the table one time, and let it accept unknown keys. All
  other tables stay strict.
- **An older Kubiq refuses signature format 2.** A wrong `SIGNATURE` is an error and never reads as "not
  signed". Ship the reader before the first publish.
- **An existing author key becomes a new identity.** The old key must sign a statement that names the new
  root, or the users of that author lose their data.
- **A local version is not a gallery version.** The author has separate data for each. The interface must
  say so.

### Names

- **An id is free text.** Anybody can write `com.microsoft.x` in a manifest.
- **Two names can look the same.** Permit ASCII only in the public name, and warn about a name close to a
  known one.
- **The fields `authors` and `repository` are claims.** Show them apart from what the gallery verified.
- **A transfer is a known attack.** A new owner of a popular space can ship malware. Treat a transfer as a
  key change, and ask for each consent again.

### The service

- **The gallery is a target.** Sign its records with a key that Kubiq holds. Add a sequence number and an
  end date, or an attacker can hide a yank or an update. Plan the change of this key before the first
  release.
- **An address of a user is an attack path.** Refuse private addresses, check each redirect, and limit the
  size and the time.
- **The check runs code on input from strangers.** `check` runs the compiler in the process that calls it.
  Run it in an isolated process with no network and no secret. The gallery does not run the tests of a
  space.
- **A release asset can change.** The owner can replace the file at the same address. Pending keeps the
  bytes, and the hash decides.
- **With no mirror, links stop working.** Each author can also see the IP address of the users.
- **Pending versions can fill the storage.** Limit them to one for each space, and limit the submits for
  each account.
- **A yanked version number stays used.** Nobody can publish other bytes with the same version.
- **An owner can want to delete a space.** Deletion breaks its users. Permit a yank, and delete the bytes
  only for a legal reason or a leaked secret.

### People

- **People confirm without reading.** Keep the page of a normal version to one screen. Use a strong warning
  only for a real change.
- **An offline client does not know about a yank.** It shows the age of its last check.
- **A yank can be an attack.** A thief with the account can stop a popular space. Tell all members at once,
  and let the gallery reverse a yank. The passkey is the first wall.

### Law and operation

- A public host needs reports, takedowns, terms and a licence that permits the mirror.
- EU rules apply, the DSA and the GDPR among them. Get legal advice before open registration.
- Somebody must answer a malware report quickly, also on a weekend.

## 11. Changes to the current design

- `D314` says that only the user publishes. It stays true for the confirmation. It needs a new text,
  because CI can sign and submit.
- `G658` closes for a space from the gallery.
- `Bundle::identity` gets a case for a space from the gallery.

## 12. Order of work

1. **Format.** Root and release keys, signature format 2 and `[links]`.
2. **Closed gallery.** Invited publishers, GitHub login, passkeys, confirmation, signed records, manual
   updates and yanks.
3. **CI.** OIDC, API keys and the state API.
4. **Open registration.** After the worker lock on macOS and Windows, with reports and moderation.

## 13. Decisions to take

| Question | Recommendation |
|---|---|
| Does the gallery keep a mirror? | Yes. Without one, an install depends on the host of each author |
| Does it hold private spaces of a company? | Not in the first release. It adds access control |
| Can the gallery yank a space against the publisher? | Yes, for malware and legal reasons, with a public reason |
| How long does an automatic update wait? | Three days |
| How old can the list of yanks be before Kubiq refuses an install? | One day |
