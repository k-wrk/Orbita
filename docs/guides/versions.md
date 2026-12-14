# One Orbita version per project

A project says which Orbita it needs, and `ob` runs the project on that version. Two projects on
one machine can use two versions, and a teammate or a CI job runs the version you ran.

## Pin the version

`ob init` writes the pin for you. It is one line in `ob.toml`:

```toml
[project]
orbita = "^0.9.8"
```

The value is a version requirement, read the way Cargo reads it:

| You write | It accepts |
| :--- | :--- |
| `"^0.9.8"` or `"0.9.8"` | `0.9.8` up to, not including, `0.10.0` (before 1.0 the minor version is the compatibility line) |
| `"^1.2"` | `1.2.0` up to, not including, `2.0.0` |
| `"=0.9.8"` | exactly `0.9.8` |
| `">=0.9.8, <0.11"` | a range |

A project with no `[project]` section runs on whichever `ob` you start. Nothing changes for it.

## What `ob` does with the pin

Every `ob` command in a project reads the pin first:

1. The running version satisfies it: the command runs.
2. It does not, and an installed version does: `ob` hands the command to the highest installed
   version that satisfies it, with the same arguments, and returns its exit code.
3. It does not, and nothing installed does: `ob` stops and prints the command that fixes it.

```text
this project needs Orbita ^0.9.8 ([project] orbita in ob.toml), but this is ob 0.9.7 and no installed version matches
  install one with: ob install 0.9.8
  list the installed versions with: ob self list
```

`ob doctor` reports the same mismatch as a failed check, so you can read it without the command
refusing to start. `ob install` and `ob self` never hand over: they are what repairs the mismatch.

## Install a version

```bash
ob install            # the version in ob.lock, else the lowest version the project's pin accepts
ob install 0.9.8      # a specific version
ob install 0.9.8 --yes
```

`ob install` is the only command that downloads anything, and it asks first:

```text
Download Orbita 0.9.8 (ob-macos-arm64.tar.gz) from https://github.com/k-wrk/Orbita/releases/download and install it in ~/.orbita/versions/0.9.8? [y/N]
```

It downloads the archive of your platform from the release, checks it against the release's
`SHA256SUMS`, runs the new binary once to confirm it reports that version, and only then moves it into
place. A mismatch installs nothing. Without a terminal (CI), it refuses unless you pass `--yes`.

Versions live side by side in `~/.orbita/versions/<version>/`. Set `ORBITA_HOME` to use another folder,
and `ORBITA_RELEASE_URL` to download from a mirror that serves the same layout as the GitHub release
(`<base>/v<version>/<archive>` and `<base>/v<version>/SHA256SUMS`).

```bash
ob self list
```

```text
Installed versions (/home/you/.orbita/versions):
  0.9.8  (running, matches the project)
Running: ob 0.9.8 (/home/you/.orbita/versions/0.9.8/ob)
Project pin: ^0.9.8
```

## Scripts use the same binary

A script in `[scripts]` that calls `ob` runs the binary that started it, not whichever `ob` comes first
in `PATH`. The path of that binary is in `OB_BIN` for the script. So `ob run dev`, which runs
`ob run --watch src/main.tyl`, never starts a different version of itself.

## Lock the version

The pin says which versions are acceptable; `ob.lock` says which one the project was last built with.
`ob sync` writes it the first time, and `ob self lock` records the running version whenever you decide to
move:

```toml
[orbita]
version = "0.9.9"
```

Commit `ob.lock`. A new machine runs `ob install` and gets exactly that version, and `ob doctor` warns
when the running `ob` is not the locked one:

```text
[warn] orbita lock   ob.lock records Orbita 0.9.9 but this is 0.9.11; run `ob self lock` to record this one, or `ob install 0.9.9` to get the locked one
```

The lock holds no hash: a release archive differs on every platform, so a hash could not be shared by the
team. The archive you download is checked against the release's `SHA256SUMS` when it is installed.
`ob self list` shows the locked version next to the installed ones.

## Remove versions you no longer use

Installed versions pile up. `ob self prune` removes the ones nothing needs:

```bash
ob self prune --dry-run   # list what would go
ob self prune             # asks first
ob self prune --keep 2    # also keep the two newest
```

A version stays when it is the running one, the newest installed (or the `--keep` newest), the one a
project locks in `ob.lock`, or the one a project's pin would pick. "A project" means every folder where a
pinned `ob` command has run; folders that no longer exist are ignored. Orbita keeps that list in
`~/.orbita/projects`, one path per line, and writes to it only when `~/.orbita` already exists.

## Update a project

```bash
ob upgrade --check    # what the newest release would change, and what it BREAKS
ob upgrade            # install it, move the pin in ob.toml and the lock in ob.lock
ob upgrade --to 0.9.12
```

`ob upgrade` starts from the version in `ob.lock` (or the running one), finds the target in the GitHub
releases, and prints every **BREAKING** entry of every release between the two, read from the release
notes (they are the changelog sections). It asks before it installs. Afterwards it rewrites
`[project] orbita` to `^<version>` and records the version in `ob.lock`. Then run `ob doctor` and
`ob test`, and read the [upgrade guide](https://github.com/k-wrk/Orbita/blob/main/UPGRADE.md) for that version.

By hand, the same steps are: `ob install <version>`, raise the pin in `ob.toml`, `ob self lock`.

## In CI and in a Dockerfile

Install the version the project pins, with `--yes`, before the first command:

```bash
ob install --yes
ob test
```

For a deployed binary you do not need any of this: `ob build --compile` embeds the runtime that built it.
