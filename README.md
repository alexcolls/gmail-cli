# gmail-cli

Gmail in your terminal: a full-screen inbox, and commands you can use in scripts.

[![CI](https://github.com/alexcolls/gmail-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/alexcolls/gmail-cli/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/gmail-cli.svg)](https://crates.io/crates/gmail-cli)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

This is an unofficial project. It is not affiliated with, or endorsed by, Google.

## Install

**macOS and Linux**

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/alexcolls/gmail-cli/releases/latest/download/gmail-cli-installer.sh | sh
```

**Windows**

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/alexcolls/gmail-cli/releases/latest/download/gmail-cli-installer.ps1 | iex"
```

**Homebrew**

```sh
brew install alexcolls/tap/gmail-cli
```

**Cargo** (needs Rust 1.98 and a C compiler)

```sh
cargo install gmail-cli
```

The [releases page](https://github.com/alexcolls/gmail-cli/releases) has the programs themselves,
with checksums.

## Sign in

```sh
gmail login
```

It offers three ways:

| | What you do | Good to know |
|---|---|---|
| **Sign in with Google** | Approve in your browser | Only in the builds from the releases page and Homebrew, once Google has reviewed the app |
| **Personal setup** | Create your own free Google app first. The program opens the right page and finds the file you download | Once per Google account. Nobody else can use your app |
| **App password** | Paste a 16-letter password that Google makes for one app | Needs 2-step verification. Cannot change filters, the vacation reply or the signature. Gives access to the whole mailbox |

Working over SSH? Add `--no-browser`, open the link on any computer, and paste the address you end
at. You can sign in to several accounts: `gmail accounts` lists them, `gmail use` changes the current
one, and `-a <address>` picks one for a single command.

`gmail logout` ends the access at Google too. App passwords are the exception: only you can remove
those, and the program shows you where.

## Use

Run `gmail` alone for the full-screen inbox. Press `?` there to see all keys.

Or use commands:

```sh
gmail inbox --unread
gmail search from:ana has:attachment newer_than:7d
gmail read 19b2f0c4d5e6a7b8
gmail download 19b2f0c4d5e6a7b8 --to ~/Documents

gmail send --to ana@example.com --subject "Hello" --body "See you at 10" --attach plan.pdf
gmail reply 19b2f0c4d5e6a7b8 --all        # opens your editor
echo "Backup done" | gmail send --to me@example.com -s "Backup"

gmail archive 19b2f0c4d5e6a7b8
gmail trash --query "older_than:1y category:promotions"   # shows how many, and asks first
gmail label add Work 19b2f0c4d5e6a7b8

gmail filters create --from news@example.com --label News --archive
gmail vacation on --message "Back on Monday" --until 2027-01-31
```

| | Commands |
|---|---|
| Accounts | `login` `logout` `accounts` `use` |
| Read | `inbox` `search` `read` `thread` `download` `stats` |
| Write | `send` `reply` `forward` `drafts` |
| Organize | `archive` `trash` `restore` `spam` `mark` `label` `delete --forever` |
| Settings | `labels` `filters` `vacation` `signature` |
| Shell | `completions` |

`gmail help <command>` explains each one. Searches take the
[same words as Gmail](https://support.google.com/mail/answer/7190).

### In scripts

- Add `--json` to any command that shows something.
- A command that fails says why on standard error, and ends with a code other than 0.
- Changing messages by search asks first. Add `--yes` to skip the question.
- A message is never sent twice. If the connection breaks at the wrong moment, the command fails and
  tells you to look in Sent.

### For AI agents

Google asks AI agents to reach Gmail only through
[its own MCP server](https://developers.google.com/workspace/gmail/api/guides/configure-mcp-server),
with a sign-in of their own, from 1 February 2027. `gmail mcp` connects your agent to it:

```sh
gmail mcp login                       # once per account, in a terminal
claude mcp add gmail -- gmail -a you@gmail.com mcp   # Claude Code; other agents run the same command
```

- Google's server does the work, so the agent gets Google's tools: search, read, drafts, labels, and
  sending.
- Sending, replying, forwarding and trashing ask you first, in your agent. An agent that cannot ask
  gets no tools to send, and writes drafts instead.
- `gmail mcp` keeps nothing, and passes each request to Google as it comes. `gmail logout` ends the
  access of agents too.
- `gmail mcp login` asks you to create a Google app for agents, as Google requires one apart from the
  app of `gmail`. Release builds bring one, so they skip that step.
- `-a` keeps the agent on that account, whichever one `gmail use` chose last.

### Permanent deletion

`gmail trash` is enough for most people: Gmail empties Trash after 30 days. To delete at once and for
good, first allow it with `gmail login --allow-permanent-delete`, then use `gmail delete --forever`.

## Privacy and security

- Your mail goes between your computer and Google. There is no other server, and no tracking.
- The sign-in is kept in the keyring of your system. Without one, it goes in a file that only you can
  read, and the program tells you.
- Messages cannot send control codes to your terminal, and attachments cannot choose their folder.

See the [privacy policy](docs/privacy.html), and [how to report a problem](SECURITY.md).

## Settings

| Variable | What it does |
|---|---|
| `GMAIL_ACCOUNT` | The account to use, like `-a` |
| `GMAIL_DIR` | Where the list of accounts is |
| `GMAIL_NO_KEYRING` | Keep sign-ins in files, even if there is a keyring |
| `VISUAL`, `EDITOR` | The editor to write with |
| `NO_COLOR` | No colors |

## Develop

```sh
cargo test      # needs no account: the tests bring their own servers
cargo clippy --all-targets
cargo fmt
```

## License

[MIT](LICENSE)
