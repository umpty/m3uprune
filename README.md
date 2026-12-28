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

Then write a new list without the dead channels and those with the same address and the same options as an earlier one: only the name, logo, number, group and guide may differ. Every other byte stays, and the old list is not touched:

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

It was tested against made up providers that behave badly on purpose, and not yet against a real one. Look at `clean --dry-run` before you trust it.

### How long it takes

Most accounts allow one connection, and many providers count it for a while after it is closed. A tool that asks faster is refused, and calls channels dead that work. So this one watches one channel at a time for each provider, and learns how long the pause has to be. When the account says that it allows more connections, it uses up to four and leaves one free for you. Different providers are asked at the same time.

| For one provider | Time |
|---|---|
| 120 channels that work, without delay at the server | 2 minutes, one second each |
| 40 channels, of which 4 are gone, and a connection that counts for 2 seconds | 14 minutes |
| The same, and a connection that counts for 10 seconds | 22 minutes |
| 40 channels, of which 28 are gone, a connection that counts for 75 seconds, and 404 for a stream too many | 41 minutes, or 49 when the account does not tell what it allows |
| The same with 412 channels, of which 400 are gone | 47 minutes |
| Each channel that does not answer, over both rounds | 17 seconds |
| Each channel that works, where a connection counts for 75 seconds | 2 minutes |

Real servers take longer to start a stream. For 20,000 channels count on 6 hours at the very least, and on a day or more when many do not answer: use `--group` to check a part. As soon as one channel does not work, the check takes at least eleven minutes, because it is asked for again. The check starts with an estimate. Ctrl-C stops it, and `--resume` goes on with it until a day after the last answer.

Nobody else can watch with the same account during a check when it allows one connection.

### When a channel is called dead

Only with proof: its own address says twice, ten minutes apart, that it does not exist (404 or 410). Shortly before the second time, the same server gives several streams in a row, so that no limit is in the way. Right after it, a channel that works still works. A server name that does not exist needs no such proof, only other servers that answer.

Everything else is refused or unsure, with the reason, and stays in the list. That means:

- When its address redirects to one that is 404, or its list answers and the parts in it are 404, a channel is unsure: a player may know another way.
- When nothing at a server works, none of its channels is dead.
- When a provider once says 404 of a channel that works, as some do when there are too many connections, none of its channels is dead.
- When half of the channels that were gone come back, none of the others is dead.
- A channel that only exists at some hours and gives 404 outside them is dead by this rule. Check at an hour at which it should work.

One mistake remains possible: a server that fails for a short while with 404 at two exact moments, once in each round and the second time between two proofs, makes channels dead that work.

After ten bad answers in a row a provider is left alone. A 404 only counts as one once it is known to come from a limit, so a provider that uses it for that can see up to thirty refusals in a row.

### What it does with your login

The addresses in a list hold your user name and password. They go to the server in the list and nowhere else. No address is ever shown. A login is replaced by `***` when it is in the name of a channel, as far as an address shows what is a login: a user name and password in the usual places, a value with a name such as `token`, and any part that looks made up or that all channels of a server have in common. When only that last sign says so, a word that also names a group or several channels stays readable. The results of a check are kept for a month, with hashes instead of addresses.

### What to know

- It proves that sound or pictures arrive. It does not look at them: a black picture works.
- `udp://`, `rtp://`, `rtsp://` and the like are not checked, and DASH is called unsure.
- A film without a known ending in its address, such as `.mp4`, is called unsure when it is small, because notices of a provider look the same.
- A server in your own network is only asked when `--allow-local` names it.
- Some providers only answer to a player they know. Then many channels are refused, and `--user-agent` gives another name.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md). `cargo bench` measures the budgets in [docs/brief.md](docs/brief.md).

## License

[MIT](LICENSE)
