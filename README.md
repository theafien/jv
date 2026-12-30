# jv

**English** | [Português](README.pt-BR.md)

`jv` manages the Java tools of a project: **JDK, JRE, Maven, Gradle, Groovy and the Android SDK**. Say which versions the project needs, and `jv` downloads them, checks them and runs them. It aims to do for Java what [uv](https://github.com/astral-sh/uv) does for Python versions and environments.

```console
$ jv use jdk@21 maven@3.9
$ jv mvn verify
```

This works on a machine without Java. Nothing is installed system-wide, and no administrator rights are needed.

> [!NOTE]
> `jv` is at an early stage: commands and file formats may still change.

## Features

- **Versions per project**, in a `jv.toml` that you commit.
- **The same versions everywhere**, with a `jv.lock` that covers Windows, Linux and macOS.
- **Installs on demand**: `jv run`, `jv mvn` and `jv gradlew` download what is missing.
- **Several versions side by side**, shared between projects.
- **Checked downloads**: every file must match its published checksum.
- **Works with existing projects**: reads `.java-version`, `.sdkmanrc` and the Maven and Gradle wrappers.
- **A `.jvenv` folder** that editors can point to, with scripts to activate it in a terminal.

`jv` does not replace Maven or Gradle. They still build the project and resolve its dependencies; `jv` chooses which version of them runs, and on which Java.

## Installation

On Windows, in PowerShell:

```powershell
irm https://github.com/theafien/jv/releases/latest/download/install.ps1 | iex
```

On Linux:

```sh
curl -fsSL https://github.com/theafien/jv/releases/latest/download/install.sh | sh
```

Both check the download, copy `jv` to its own folder and need no administrator rights. On Windows that folder is added to your `PATH`; on Linux you get the line to add. `jv self update` installs newer versions.

There are no ready-made programs for macOS yet. There, build `jv` from source, with [Rust](https://rustup.rs) and a C compiler:

```sh
cargo install --locked --git https://github.com/theafien/jv javenv
```

The [releases](https://github.com/theafien/jv/releases) can also be downloaded by hand. With the [GitHub CLI](https://cli.github.com), check that a file was built by this repository:

```sh
gh attestation verify <file> --repo theafien/jv
```

## Getting started

In the folder of an existing project:

```sh
jv init            # creates jv.toml from pom.xml, build.gradle or the wrappers
jv mvn verify      # or: jv gradlew build
```

To choose the versions yourself:

```sh
jv use jdk@21 gradle@9
jv run java -version
```

## Commands

| Command | What it does |
|---|---|
| `jv init` | Creates `jv.toml` for the project in this folder |
| `jv use jdk@21 maven@3.9` | Changes the versions of the project; `--global` sets your own defaults |
| `jv run <program>` | Runs a program with the versions of the project |
| `jv mvn ...`, `jv gradlew ...` | Run Maven and Gradle |
| `jv lock` | Records exact versions in `jv.lock`; `--upgrade` looks for newer ones |
| `jv sync` | Installs what is in `jv.lock` and updates `.jvenv` |
| `jv venv` | Creates or updates `.jvenv` without creating a lock |
| `jv which mvn` | Shows which program would run, and why |
| `jv jdk install 21` | Installs a version; also `list` and `uninstall`; `--vendor zulu` chooses who builds it |
| `jv jre`, `jv maven`, `jv gradle`, `jv groovy` | The same, for the other tools |
| `jv android install 36` | Installs Android SDK packages, after you accept their licenses |
| `jv shims enable` | Makes `java`, `mvn` and others follow the folder you are in |
| `jv doctor` | Looks for problems with `PATH`, variables and the project |
| `jv self install`, `jv self update` | Install and update `jv` itself |
| `jv cache clean` | Deletes downloaded data; installed versions are kept |

`--offline` never uses the network. `--locked` fails if `jv.lock` is missing or out of date. Use `jv help <command>` for the details.

Note the difference between `jv gradle`, which manages versions of Gradle, and `jv gradlew`, which runs it. `jv maven` and `jv mvn` work the same way.

## jv.toml

```toml
[java]
version = "21"      # also "21.0.13", ">=17,<22" or "lts"
kind = "jdk"        # or "jre"
vendor = "temurin"  # or "zulu", "corretto", "liberica", "graalvm"

[tools]
maven = "3.9"
gradle = "9"
groovy = "6"

[tools.runtime]     # optional: the Java that runs a tool
gradle = "21"
```

`[tools.runtime]` is for projects on an old Java. Gradle 9, for example, needs Java 17 or later to run, but can compile a Java 8 project. `jv` tells Gradle and Maven where the Java of the project is, and the project selects it with toolchains.

Versions are looked for in this order:

1. options such as `jv run --java 21`
2. the variables `JV_JAVA`, `JV_MAVEN`, `JV_GRADLE` and `JV_GROOVY`
3. `jv.toml`, in this folder or the closest one above
4. `.java-version` and `.sdkmanrc`
5. the Maven and Gradle wrappers
6. your own defaults, set with `jv use --global`

## jv.lock

`jv lock` records the version, address and checksum of each tool, for every platform where it exists. Commit the file, and install from it in CI:

```sh
jv sync --locked
jv --locked mvn verify
```

Locked versions only change when you change the project or run `jv lock --upgrade`. Addresses that are not the official ones for a version are refused, so a project cannot replace a tool with another file.

## GitHub Actions

This installs what is in `jv.lock` and puts it in `PATH`, for all later steps:

```yaml
steps:
  - uses: actions/checkout@v7
  - uses: theafien/jv@v0
  - run: mvn verify
```

Installed versions are cached until `jv.lock` changes. There are options for the version of `jv` (`version`), the folder of the project (`working-directory`), and to only install `jv` (`sync: false`). It works on Windows and Linux.

## Editors and terminals

`jv sync` and `jv venv` create `.jvenv`, which ignores itself in Git. Set the JDK of your editor to `.jvenv/java`: the path stays the same when the version changes.

To use the versions directly in a terminal:

| Shell | Command |
|---|---|
| bash, zsh | `source .jvenv/bin/activate` |
| PowerShell | `.jvenv\bin\activate.ps1` |
| cmd | `.jvenv\bin\activate.bat` |

`deactivate` undoes it; in cmd, run `.jvenv\bin\deactivate.bat`.

## Switching versions automatically

With shims, the usual commands use the versions of the folder you are in, without `jv run` and without activating anything:

```console
$ jv shims enable
$ cd project-on-17 && java -version
openjdk version "17.0.21.1" 2026-11-17
$ cd ../project-on-21 && java -version
openjdk version "21.0.13.1" 2026-11-17 LTS
```

Where nothing chooses a version, they run the program that the machine already had. `jv shims disable` removes them.

On Windows, `jv` adds its folder to your own `PATH`; on other systems it prints the line to add. Windows puts the `PATH` of the system before yours, so a Java that was installed for all users still comes first. `jv doctor` tells you when that happens and what to do.

## Configuration

Everything is kept in `%LOCALAPPDATA%\jv` on Windows and `~/.local/share/jv` on Linux and macOS. Set `JV_HOME` to use another folder. Your own settings go in `config.toml` there:

```toml
[java]
version = "21"      # for folders that do not choose one

[mirrors]           # also: gradle, adoptium, github, foojay, azul, corretto and android
maven = "https://nexus.example.com/repository/maven-central"

[network]
proxy = "http://proxy.example.com:8080"
certificates = "company.pem"
```

Mirrors, proxies and certificates are not accepted in `jv.toml`, so that a project cannot decide where programs come from.

## Where the files come from

| Tool | Source | Checksum |
|---|---|---|
| Temurin (the default) | [Eclipse Adoptium](https://adoptium.net) | SHA-256 |
| Zulu | [Azul](https://www.azul.com/downloads/), found with [Foojay](https://foojay.io) | SHA-256 |
| Corretto | [Amazon](https://aws.amazon.com/corretto/) | SHA-256 |
| Liberica | [BellSoft](https://bell-sw.com), found with Foojay | SHA-1, the only one that Foojay has |
| GraalVM Community | [GitHub](https://github.com/graalvm/graalvm-ce-builds), found with Foojay | SHA-256 |
| Maven, Groovy | [Maven Central](https://repo.maven.apache.org/maven2) | SHA-512, or SHA-1 for old versions |
| Gradle | [services.gradle.org](https://services.gradle.org) | SHA-256 |
| Android SDK | [Google](https://developer.android.com/studio) | SHA-1, the only one published |

Nothing is installed without a checksum. For Corretto, only the newest release of each line is offered, because Amazon only has an index of those; a version in `jv.lock` can still be installed later. GraalVM has no JRE, and early access builds only come from Temurin.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

The tests use a fake server. The project in [`e2e/`](e2e) is installed and built with the real ones, in a separate workflow.

## License

Licensed under either the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your option. Unless you say otherwise, contributions are offered under both.
