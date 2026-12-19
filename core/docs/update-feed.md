# The update feed

How a Linux Pacer learns that there is a newer one. Read by `crates/update`, written by
`crates/sign`, and by the install script. On a Mac, Sparkle does this
([`docs/releasing.md`](../../docs/releasing.md)).

**A machine installs a program only if its SHA-256 is in a feed signed by both of
Pacer's keys.** Nothing else counts: not the address, the certificate, or who stores the
files. Each channel has one file, `updates/<channel>.feed` on the site, with the same file
in the repository as a second address. A program knows only the addresses and public keys it
was built with, so **the addresses never move**.

```
pacer-feed 1
ed25519 <signature, base64>
ml-dsa-65 <signature, base64>

{
  "format": 1,
  "channel": "stable",
  "issued": 1800000000000,
  "expires": 1807776000000,
  "releases": [
    {
      "version": "0.3.0",
      "published": 1800000000000,
      "rollout_hours": 48,
      "minimum": "0.2.0",
      "builds": {
        "linux-aarch64": { "url": "https://…", "size": 8123456, "sha256": "9f86…0a08" }
      }
    }
  ]
}
```

What is signed is every byte after the first empty line, as it is. Nothing is sorted or
reformatted first. Signatures and text are one file, so they cannot be out of step.
Ed25519 is RFC 8032 and ML-DSA-65 is FIPS 204 with an empty context, so OpenSSL 3.5 checks
them (`pkeyutl -verify -rawin`).

| Field | Meaning |
| --- | --- |
| `format` | A program that knows only 1 refuses 2 and says to run the install script. New fields do not need a new format: what is unknown is passed over. |
| `channel` | A feed for one channel cannot be shown to a machine on another. |
| `issued`, `expires` | UTC milliseconds. See "An old feed". |
| `releases` | Newest first. A machine takes the newest that is newer than itself, not pulled, has a build for it, and whose `minimum` it has reached. |
| `rollout_hours` | Each machine's turn comes at a fixed point in these hours, worked out from its random id and the version. The id is never sent. Until then it takes the release before. Someone who types `pacer update` does not wait. 0: everyone at once. |
| `minimum` | The oldest version that can go straight to this one. Older ones take a release in between; if there is none, they say to run the install script. |
| `pulled` | Nobody is given it any more. Machines that have it stay on it until a newer one is out: Pacer never goes back. |
| `size` | The download stops there, whatever the server sends. |

**An old feed** is still correctly signed, so someone who controls the network could show it
to hold machines back. A machine remembers the newest `issued` it has seen and refuses
anything older. One that has seen nothing is protected by `expires`, 90 days: sign again
before then (`pacer-sign renew`). An expired feed stops updates, not Pacer.

## Who looks, and when

| | Looks by itself | `pacer update` |
| --- | --- | --- |
| Put there by the install script | yes, unless turned off | installs |
| One of our builds, put there by hand | only once turned on | installs |
| Homebrew, a distro, Nix, built from source | never | says what to do instead |

**Only the daemon looks by itself:** a minute after it starts and then every 6 hours, which
it remembers over a restart (`update-looked` in the data folder). When nobody answers it
tries again every hour. Each reason why there was no update is in its log once, and the last outcome is in
`update-trouble.json` in the data folder: `pacer doctor` says that updates fail after two looks in
a row that did, or at once for a feed that was refused, and asks the network nothing itself. It is
gone after the next look or update that went well, whoever asked for it, and nothing is said while
the daemon does not look.
The install script also replaces a program that is byte for byte one of the builds in the feed, when
the note in the data folder is gone; any other file of that name is left alone.
`pacer update --automatic on|off` is the switch, a setting of this computer
(`update.automatic`). No other command goes to the network or waits for it, so without a
daemon Pacer stays as it is until somebody types `pacer update`, and does not mention newer
versions, as it cannot know of them. What else the daemon asks servers for has switches of
its own: [`pacer online`](online.md).

**The daemon ends when it was replaced,** by itself, the install script, Homebrew or a
person: another file lies where it was started from, or the link it was started through
leads elsewhere. It looks every 5 seconds, finishes what it is storing, and ends with exit
code 0. So its service has to start it again whenever it ends (`Restart=always`), and has to
name a path that stays: `~/.local/bin/pacer` or Homebrew's `opt/pacer/bin/pacer`, never one
with a version in it.

**The first thing the new version does** is `after_an_update` in `crates/pacer/src/update.rs`:
at each start of the daemon, and after `pacer update` and the install script through
`pacer update --finish`, which every later version has to understand.

## Replacing a key

Feeds may carry several signatures of a kind, and a program may trust several keys of a
kind. One good signature of each kind is enough.

1. Make the new key. Release a version that trusts the old and the new one
   (`TrustedKeys::pacer`). Its feed is signed with the old key.
2. From then on sign with both. Older programs read the old signature, newer ones either.
3. Later, release a version that trusts only the new key. Go on signing with both while
   versions from before step 1 are in use; it costs 4 KB. When the old signature goes, they
   can no longer read the feed and need the install script.

**One private key is stolen:** it signs nothing alone. Replace it as above.
**Both are stolen:** whoever also controls what the machines download can install
anything. Do step 1 at once, stop using the old keys, and tell people to run the install
script; no signature can fix this.

## If one of the two algorithms is broken

Nothing happens to machines out there: the other signature is still needed and still
holds. Release a version that asks for a third kind beside the good one, and go on writing
the broken kind for older programs, which still look for it. A line of a kind they do not
know they pass over.

The same goes for a mistake in one of the two libraries. They share no code with each other
or with the TLS.

## Signing

`pacer-sign` (`add`, `pull`, `renew`, `check`) takes the private keys from
`CORE_UPDATE_ED25519_KEY` and `CORE_UPDATE_MLDSA65_KEY` (PEM, as `openssl genpkey` writes
them), reads its own output back with Pacer's public keys, and writes nothing if that
fails. The rollout counts from the moment of `add`, so publish the same day.

In the release workflow `add` runs in a container with no network, its builds read-only and one
folder to write the feed in. Only the feed is taken from it, into another folder, and `check` reads
that once more in a container of the same kind that has no key and sees nothing else.
`check` also refuses a feed with a line in its head that is not a signature of a kind we write
(a machine would pass over it). That keeps a program that turned bad from carrying a key out in
a file or in the log; it cannot keep it from hiding one inside a signature, which looks like any
other. `core/install/test/sign-job.sh` runs the workflow's step with such a program.

## The first install

A shell cannot check an ML-DSA signature on most machines, and whoever could change the
feed on the site could change the install script too. So the script does not pretend: **a
first install trusts the site over HTTPS.** It takes the size and SHA-256 from the feed
there, so whoever only controls where the programs are stored (GitHub releases) gains
nothing. From then on the program trusts the two keys alone. To check by hand, with
OpenSSL 3.5 and the public keys in `crates/update/trusted` (raw; put the 12 bytes
`302a300506032b6570032100`, or the 22 bytes `308207b2300b0609608648016503040312038207a100`,
in front):

```sh
sed '1,/^$/d' stable.feed > text
sed -n 's/^ml-dsa-65 //p' stable.feed | base64 -d > signature
openssl pkeyutl -verify -rawin -pubin -inkey ml-dsa-65.der -sigfile signature -in text
```
