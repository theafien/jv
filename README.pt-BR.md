# jv

[English](README.md) | **Português**

O `jv` cuida das ferramentas Java de um projeto: **JDK, JRE, Maven, Gradle, Groovy e SDK do Android**. Você diz de quais versões o projeto precisa, e o `jv` baixa, confere e executa. A ideia é fazer pelo Java o que o [uv](https://github.com/astral-sh/uv) faz pelas versões e pelos ambientes do Python.

```console
$ jv use jdk@21 maven@3.9
$ jv mvn verify
```

Isso funciona em uma máquina sem Java. Nada é instalado no sistema, e não é preciso ser administrador.

> [!NOTE]
> O `jv` está em fase inicial: os comandos e formatos de arquivo ainda podem mudar.

## Recursos

- **Versões por projeto**, em um `jv.toml` que vai para o Git.
- **As mesmas versões em todo lugar**, com um `jv.lock` que vale para Windows, Linux e macOS.
- **Instalação sob demanda**: `jv run`, `jv mvn` e `jv gradlew` baixam o que faltar.
- **Várias versões lado a lado**, compartilhadas entre os projetos.
- **Downloads conferidos**: todo arquivo precisa bater com o hash publicado.
- **Funciona com projetos existentes**: lê `.java-version`, `.sdkmanrc` e os wrappers do Maven e do Gradle.
- **Uma pasta `.jvenv`** para configurar no editor, com scripts para ativar no terminal.

O `jv` não substitui o Maven nem o Gradle. Eles continuam compilando o projeto e resolvendo as dependências; o `jv` escolhe qual versão deles roda, e em qual Java.

## Instalação

No Windows, pelo PowerShell:

```powershell
irm https://github.com/theafien/jv/releases/latest/download/install.ps1 | iex
```

No Linux:

```sh
curl -fsSL https://github.com/theafien/jv/releases/latest/download/install.sh | sh
```

Os dois conferem o download, copiam o `jv` para uma pasta própria e não precisam de administrador. No Windows, essa pasta entra no seu `PATH`; no Linux, o instalador mostra a linha que você deve adicionar. O `jv self update` instala versões mais novas.

Ainda não há programas prontos para macOS. Nele, compile o `jv` a partir do código-fonte, com [Rust](https://rustup.rs) e um compilador C:

```sh
cargo install --locked --git https://github.com/theafien/jv javenv
```

Também dá para baixar as [versões publicadas](https://github.com/theafien/jv/releases) à mão. Com a [CLI do GitHub](https://cli.github.com), confira se um arquivo foi gerado por este repositório:

```sh
gh attestation verify <arquivo> --repo theafien/jv
```

## Primeiros passos

Na pasta de um projeto existente:

```sh
jv init            # cria o jv.toml a partir do pom.xml, do build.gradle ou dos wrappers
jv mvn verify      # ou: jv gradlew build
```

Para escolher as versões:

```sh
jv use jdk@21 gradle@9
jv run java -version
```

## Comandos

| Comando | O que faz |
|---|---|
| `jv init` | Cria o `jv.toml` do projeto nesta pasta |
| `jv use jdk@21 maven@3.9` | Muda as versões do projeto; `--global` define os seus padrões |
| `jv run <programa>` | Executa um programa com as versões do projeto |
| `jv mvn ...`, `jv gradlew ...` | Executam o Maven e o Gradle |
| `jv lock` | Grava as versões exatas no `jv.lock`; `--upgrade` procura mais novas |
| `jv sync` | Instala o que está no `jv.lock` e atualiza o `.jvenv` |
| `jv venv` | Cria ou atualiza o `.jvenv` sem criar um lock |
| `jv which mvn` | Mostra qual programa seria executado e por quê |
| `jv jdk install 21` | Instala uma versão; há também `list` e `uninstall`; `--vendor zulu` escolhe o fornecedor |
| `jv jre`, `jv maven`, `jv gradle`, `jv groovy` | O mesmo, para as outras ferramentas |
| `jv android install 36` | Instala pacotes do SDK do Android, depois que você aceita as licenças |
| `jv shims enable` | Faz `java`, `mvn` e outros seguirem a pasta em que você está |
| `jv doctor` | Procura problemas no `PATH`, nas variáveis e no projeto |
| `jv self install`, `jv self update` | Instalam e atualizam o próprio `jv` |
| `jv cache clean` | Apaga os dados baixados; as versões instaladas ficam |

`--offline` nunca usa a rede. `--locked` falha se o `jv.lock` faltar ou estiver desatualizado. Use `jv help <comando>` para ver os detalhes.

Atenção à diferença entre `jv gradle`, que gerencia versões do Gradle, e `jv gradlew`, que o executa. Com `jv maven` e `jv mvn` é igual.

## jv.toml

```toml
[java]
version = "21"      # ou "21.0.13", ">=17,<22", "lts"
kind = "jdk"        # ou "jre"
vendor = "temurin"  # ou "zulu", "corretto", "liberica", "graalvm"

[tools]
maven = "3.9"
gradle = "9"
groovy = "6"

[tools.runtime]     # opcional: o Java que executa uma ferramenta
gradle = "21"
```

O `[tools.runtime]` serve para projetos em um Java antigo. O Gradle 9, por exemplo, precisa do Java 17 ou mais novo para rodar, mas compila um projeto Java 8. O `jv` informa ao Gradle e ao Maven onde está o Java do projeto, e o projeto o seleciona com toolchains.

As versões são procuradas nesta ordem:

1. opções como `jv run --java 21`
2. as variáveis `JV_JAVA`, `JV_MAVEN`, `JV_GRADLE` e `JV_GROOVY`
3. `jv.toml`, nesta pasta ou na mais próxima acima dela
4. `.java-version` e `.sdkmanrc`
5. os wrappers do Maven e do Gradle
6. os seus padrões, definidos com `jv use --global`

## jv.lock

O `jv lock` grava a versão, o endereço e o hash de cada ferramenta, para todas as plataformas em que ela existe. Coloque o arquivo no Git e instale a partir dele na CI:

```sh
jv sync --locked
jv --locked mvn verify
```

As versões travadas só mudam quando você muda o projeto ou roda `jv lock --upgrade`. Endereços que não sejam os oficiais de cada versão são recusados, para que um projeto não possa trocar uma ferramenta por outro arquivo.

## GitHub Actions

Isto instala o que está no `jv.lock` e coloca no `PATH`, para todas as etapas seguintes:

```yaml
steps:
  - uses: actions/checkout@v7
  - uses: theafien/jv@v0
  - run: mvn verify
```

As versões instaladas ficam em cache até o `jv.lock` mudar. Há opções para a versão do `jv` (`version`), a pasta do projeto (`working-directory`) e para instalar só o `jv` (`sync: false`). Funciona no Windows e no Linux.

## Editores e terminais

`jv sync` e `jv venv` criam a pasta `.jvenv`, que o Git já ignora. Configure o JDK do seu editor como `.jvenv/java`: o caminho continua o mesmo quando a versão muda.

Para usar as versões direto no terminal:

| Shell | Comando |
|---|---|
| bash, zsh | `source .jvenv/bin/activate` |
| PowerShell | `.jvenv\bin\activate.ps1` |
| cmd | `.jvenv\bin\activate.bat` |

`deactivate` desfaz a ativação; no cmd, rode `.jvenv\bin\deactivate.bat`.

## Troca automática de versão

Com os shims, os comandos de sempre usam as versões da pasta em que você está, sem `jv run` e sem ativar nada:

```console
$ jv shims enable
$ cd projeto-em-17 && java -version
openjdk version "17.0.21.1" 2026-11-17
$ cd ../projeto-em-21 && java -version
openjdk version "21.0.13.1" 2026-11-17 LTS
```

Onde nada escolhe uma versão, eles executam o programa que a máquina já tinha. `jv shims disable` os remove.

No Windows, o `jv` adiciona a pasta dele ao seu `PATH`; nos outros sistemas, mostra a linha que você deve adicionar. O Windows põe o `PATH` do sistema antes do seu, então um Java instalado para todos os usuários continua vindo primeiro. O `jv doctor` avisa quando isso acontece e diz o que fazer.

## Configuração

Tudo fica em `%LOCALAPPDATA%\jv` no Windows e em `~/.local/share/jv` no Linux e no macOS. Defina `JV_HOME` para usar outra pasta. As suas configurações ficam no `config.toml` dessa pasta:

```toml
[java]
version = "21"      # para pastas que não escolhem uma versão

[mirrors]           # também: gradle, adoptium, github, foojay, azul, corretto e android
maven = "https://nexus.example.com/repository/maven-central"

[network]
proxy = "http://proxy.example.com:8080"
certificates = "empresa.pem"
```

Espelhos, proxy e certificados não são aceitos no `jv.toml`, para que um projeto não possa decidir de onde vêm os programas.

## De onde vêm os arquivos

| Ferramenta | Fonte | Hash |
|---|---|---|
| Temurin (o padrão) | [Eclipse Adoptium](https://adoptium.net) | SHA-256 |
| Zulu | [Azul](https://www.azul.com/downloads/), localizado pelo [Foojay](https://foojay.io) | SHA-256 |
| Corretto | [Amazon](https://aws.amazon.com/corretto/) | SHA-256 |
| Liberica | [BellSoft](https://bell-sw.com), localizado pelo Foojay | SHA-1, o único que o Foojay tem |
| GraalVM Community | [GitHub](https://github.com/graalvm/graalvm-ce-builds), localizado pelo Foojay | SHA-256 |
| Maven, Groovy | [Maven Central](https://repo.maven.apache.org/maven2) | SHA-512, ou SHA-1 em versões antigas |
| Gradle | [services.gradle.org](https://services.gradle.org) | SHA-256 |
| SDK do Android | [Google](https://developer.android.com/studio) | SHA-1, o único publicado |

Nada é instalado sem um hash. No Corretto, só a versão mais recente de cada linha é oferecida, porque a Amazon só tem um índice dessas; uma versão que está no `jv.lock` continua podendo ser instalada depois. O GraalVM não tem JRE, e versões de acesso antecipado só vêm do Temurin.

## Desenvolvimento

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Os testes usam um servidor falso. O projeto em [`e2e/`](e2e) é instalado e compilado com os servidores reais, em um fluxo separado.

## Licença

Você pode usar o projeto sob a [licença MIT](LICENSE-MIT) ou a [licença Apache 2.0](LICENSE-APACHE), à sua escolha. Salvo indicação em contrário, as contribuições são oferecidas sob as duas.
