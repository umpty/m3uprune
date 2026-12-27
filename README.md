<img src=".github/logo.svg" width="72" height="72" alt="">

# m3uprune

Finds dead and double channels in an IPTV playlist without breaking the limits of the provider.

Not released yet.

## Install and update

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- m3uprune
```

Windows:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/umpty/install/main/install.ps1))) -Name m3uprune
```

Run the same command again to update. With Homebrew: `brew install umpty/tap/m3uprune` and `brew upgrade`.

## Usage

```sh
m3uprune check list.m3u
```

```
dead     line 21     Old Channel                      404, twice, 11 minutes apart
double   line 5      News 24 HD                       same channel as line 3, by its name
double   line 27     News 24                          same stream as line 3

works            12
dead              1
refused           0
unsure            0
not checked       0
doubles           2   1 same stream, 1 same channel by its name
```

Then write a new list without the dead channels and those with exactly the same address. Every other byte stays, and the old list is not touched:

```sh
m3uprune clean --dry-run list.m3u
m3uprune clean list.m3u -o new.m3u
```

More examples:

```sh
m3uprune check --group News --group Sport list.m3u
m3uprune check --json list.m3u > result.jsonl
m3uprune check --resume list.m3u
```

`m3uprune help check` and `m3uprune help clean` describe every option, the JSON output and the exit codes. `m3uprune completions <shell>` prints a completion script and `m3uprune man` the manual page.

### Why it takes its time

Most accounts allow one connection, and many providers count it for a while after it is closed. A tool that asks faster is refused, and calls channels dead that work. So this one watches one channel at a time for each provider, learns how long the pause has to be, and stops after ten bad answers in a row. Count on three to ten seconds for a channel, and on eleven minutes more when something does not work. Ctrl-C stops the check, and `--resume` goes on with it. When the account says that it allows more connections, it uses up to four and leaves one free for you.

A channel is only called dead when the server says twice, ten minutes apart, that it does not exist, while other channels of the same provider work. Everything else is called refused or unsure, with the reason, and stays in the list.

Nobody else can watch with the same account during a check when it allows one connection.

### What it does with your login

The addresses in a list hold your user name and password. They go to the server in the list and nowhere else. No address is ever shown, and a login is replaced by `***` wherever it turns up, also in the name of a channel. The results of a check are kept for a month, with hashes instead of addresses.

### What to know

- It proves that sound or pictures arrive. It does not look at them: a black picture works.
- `udp://`, `rtp://`, `rtsp://` and the like are not checked, and DASH is called unsure.
- A server in your own network is only asked when `--allow-local` names it.
- Some providers only answer to a player they know. Then many channels are refused, and `--user-agent` gives another name.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md). `cargo bench` measures the budgets in [docs/brief.md](docs/brief.md).

## License

[MIT](LICENSE)
