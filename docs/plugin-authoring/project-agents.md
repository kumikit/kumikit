# {{id}}

A Kumikit plugin project, made by `kumikit plugin init {{kind}}`: {{summary}}. Edit this
file as the project grows.

## Needs

{{needs}}

## Loop

Build, check and install (or reinstall) after each change:

```sh
./build.sh
{{check}}
{{add}}
```

`check` lists every problem `pack` and install would find. `add --replace` keeps the
plugin's data and grant unless it asks for more permissions; then it asks again (`--yes`
grants without asking).
{{reload}}

## Logs

{{logs}}

## Guides

`kumikit plugin docs` lists the topics; read the one for what you change before changing
it (`kumikit plugin docs manifest-core`, `ui-panel`, `wit`, `tokens`, …). They match the
installed Kumikit, so prefer them over memory.

## Publishing

{{local}}
