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
ob install            # the lowest version the project's pin accepts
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

## Update a project

1. Install the new version: `ob install <version>`.
2. Raise the pin in `ob.toml`.
3. Read the notes for that version in the [upgrade guide](https://github.com/k-wrk/Orbita/blob/main/UPGRADE.md), then run `ob doctor`, `ob test`.

## In CI and in a Dockerfile

Install the version the project pins, with `--yes`, before the first command:

```bash
ob install --yes
ob test
```

For a deployed binary you do not need any of this: `ob build --compile` embeds the runtime that built it.
