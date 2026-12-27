# Brief

| Field | Value |
|---|---|
| Size | tool |
| Blueprint | [cli.md](https://github.com/umpty/handbook/blob/main/blueprints/cli.md), with the limits and the scope of [security-tool.md](https://github.com/umpty/handbook/blob/main/blueprints/security-tool.md) |
| Stack | rust |
| Owner | ssl |

## Problem

A playlist of hundreds of channels collects dead ones and doubles. The tools that look for them open streams as fast as they can, while most accounts allow one connection. The provider refuses the rest, and the tool calls those channels dead. The list that is left misses most of what worked, and the account may be blocked.

## Users

Somebody with a playlist from a provider or from the internet, who watches it in a player such as VLC or Kodi, and who is able to run one command.

## Prior art

Four tools were run on 2026-12-27 in a container against a provider made for this: 40 channels, of which 36 work and 4 answer 404. The account allows one connection, which still counts for two seconds after it is closed. A stream too many gets 403, 429, 458, an empty answer, or a short film.

| Tool | Used or read | Gets right | Gets wrong | We take |
|---|---|---|---|---|
| IPTVChecker 2.3.3 (kristofferR) | Used, its command line | One channel at a time for a single server. Knows the limit of an account that is added to the program. Finds quality, frozen pictures and archives | Kept 1 of the 36 working channels, and 5 when the answer was 429. Without the two seconds: 1, and 8. Called the others dead or blocked by country | Asking one at a time by default |
| iptv-checker 0.30.3 (freearhey) | Used, by default and with `--parallel 1` | Small. Finds equal addresses, also behind a redirect | Kept 0 of 36, and 2 when the answer was a film. Without the two seconds up to 15. Needs ffprobe. A double gets the same mark as a dead channel | Following redirects before comparing |
| iptv-doctor 0.1.0 | Used | One command to check and one to clean | Kept 0 of 36 | The two commands |
| iptv-checker 5.0.2 (zhimin-dev) | Read, its manual | A web page, tasks on a schedule, sorts by speed | A server for one list. Many streams at once | |
| m3uclean 1.0.0 | Read, its manual | Slows down after 429 | Knows no account, and no answer but 429 | |

Nobody was found who asks a second time later, or who checks that a provider still works before believing a no.

## What makes this one worth using

It calls no channel dead because of a limit. On the same provider it keeps all 36 working channels and removes the 4 dead ones, for each of the five kinds of refusal, and is refused three or four times while it learns how long the provider wants to rest. It also does when a stream too many gets 404, the answer that looks most like a dead channel. That takes half an hour instead of four minutes, and 24 refusals, never ten in a row.

## Stack

Rust: it ships as one binary to people without a toolchain ([stack.md](https://github.com/umpty/handbook/blob/main/stack.md), step 3), and it reads answers of strangers. Threads and blocking requests are enough, because there is at most one thread for each provider and a few for its connections.

## Scope

- `m3uprune check` watches every channel for a moment, asks again later for what did not work, and says why something is dead, refused or unsure. As text or JSON, for the whole list or for groups. It can be interrupted and go on.
- `m3uprune clean` writes a new list without the dead channels and the exact doubles, and changes no other byte.

## Non goals

- Finding or downloading playlists, restreaming, recording, guides.
- Judging pictures: quality, frozen or black. That needs a decoder.
- DASH, and the protocols that only work inside the network of a provider. They are named as not checked.

## Updates

One command installs and updates it on Linux, macOS and Windows, with the umpty installer, and with Homebrew. The results of a check are kept for a month in the directory for state of the platform. The file carries a version, and a later program that cannot read it says so and asks for a new check, which costs the time of one check and nothing else.

## Budgets

| Budget | Target | Measured by |
|---|---|---|
| Start, 99th percentile of 200 runs of `--version` | under 50 ms | `cargo bench` |
| `clean` of 50,000 channels | under 1 second | `cargo bench` |
| Resident memory of `clean` of 50,000 channels | under 150 MB | `cargo bench` |
| Connections to one provider at the same time | what the account allows, less one, and one when it does not tell | `tests/cli/limits.rs`, where the server counts |
| Refusals in a row | ten | `src/lane/tests.rs` and `tests/cli/limits.rs` |

## Entry points

| Input | Defended against |
|---|---|
| Arguments | Parsed into types first. An address as list is refused, because a command line shows the login to other users. Messages about wrong usage hide logins too |
| Playlist | Any bytes, up to 512 MiB. Never written to. Names are shown without anything that a terminal obeys |
| Logins in addresses, headers and file names | Collected from the whole list before anything is written. All output goes through one place that hides them, also inside names of channels. Addresses are never shown. The results on disk hold salted hashes instead of addresses |
| Headers in the list | Only sent when they are plain text and do not change the message itself. A cookie or a login goes only to the server in the list, not to one behind a redirect |
| Server names | Looked up once, judged, and connected to at that address. Addresses in the own network are refused, in the list and behind redirects and segments, unless `--allow-local` names the server |
| Answers | Limits on time, size, redirects and the number of variants. Never written anywhere |
| State of the account | Read from the server that gets the login anyway. Only numbers and four known words are used |
| Results of an earlier check | A file that is damaged or of another version is refused |

## Choices

- **A no counts when it is clear, comes twice, and comes from a provider that works.** Clear is 404, 410 or a server name that does not exist. In between are ten minutes. Before and after the second one a channel that worked before has to work again. Without this, a provider that breaks down with 404 during the check would lose every channel. What remains is a provider that says 404 to everything during the first answer, and again for at most two minutes that lie wholly between two proofs.
- **The second no is asked for in silence.** A provider may say of a stream too many that it does not exist. So the second time these channels go first, and none is asked for within a minute after a stream.
- **The pause is learned.** It starts at one second, doubles when a refusal turns out to come from the limit, and halves after twenty channels in a row that work.
- **The same film for two channels is a notice.** A film that says that there are too many connections looks like a channel. It shows when two channels with different names give the same bytes, end at the same address after a redirect, or give the same segment. A provider that starts every stream with the same announcement is then called unsure, which removes nothing.
- **A name that does not exist counts only while other servers answer.** Otherwise a cable that is out makes everything dead.
- **Doubles by name are shown and not removed.** Equal names are used for other countries and time shifts, so the guide or the group has to agree as well, and even then it is a guess.
- **`clean` asks nobody.** It uses the last check, which may not be older than a day.
- **The user agent is the name of this program.** Some providers only answer to a player they know: `--user-agent` is there for who wants that.
- **Proxies in the environment are not used**, because the address of a server could not be judged before connecting.

## Deviations

- **No confirmation and no `--yes`.** Nothing is ever written over, unless `--force` names an output file that exists. The list itself is never replaced.
- **No audit trail on disk.** `--verbose` shows every answer. A file with everything that somebody watches has no place on a disk without being asked for.

## Done

- Against a provider that allows one connection, and refuses in each of the known ways, no working channel is called dead and each dead one is found.
- `clean` changes no byte of what it keeps.
- No login in any output, error, or file of its own.
- Every option, exit code and JSON field is documented and tested.
