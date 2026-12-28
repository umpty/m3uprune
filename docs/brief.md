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

It calls no channel dead because of a limit. On the same provider it keeps all 36 working channels. It removes the 4 dead ones when a stream too many gets 403, 429, 458, an empty answer or a short film. When that gets 404, the answer that looks most like a dead channel, it keeps these 4 as unsure. It is refused three to six times while it learns how long the provider wants to rest. No real provider was tried: that needs a subscription of one's own.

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
| Questions to a provider | ten for each channel and 200 more | `src/lane/tests.rs`, with 3,000 providers that answer at random |
| Refusals in a row | ten, and up to thirty when they are 404 and look like channels that are gone | `src/lane/tests.rs` and `tests/cli/limits.rs` |

## Entry points

| Input | Defended against |
|---|---|
| Arguments | Parsed into types first. An address as list is refused, because a command line shows the login to other users. Messages about wrong usage hide logins too |
| Playlist | Any bytes, up to 512 MiB. Never written to. Names are shown without anything that a terminal obeys |
| Logins in addresses, headers and file names | Collected from the whole list before anything is written: the usual places, and what looks made up or is common to all channels of a server. All output goes through one place that hides them, also inside names of channels. Addresses are never shown. The results on disk hold salted hashes instead of addresses |
| Headers in the list | Only sent when they are plain text and do not change the message itself. A cookie or a login goes only to the server in the list, not to one behind a redirect |
| Server names | Looked up once, judged, and connected to at that address. Addresses in the own network are refused, in the list and behind redirects and segments, unless `--allow-local` names the server |
| Answers | Limits on time, size, redirects and the number of variants. Never written anywhere |
| State of the account | Read from the server that gets the login anyway. Only numbers and four known words are used |
| Results of an earlier check | A file that is damaged or of another version is refused |

## Choices

- **A no counts only with proof.** It has to be clear: the address in the list itself says 404 or 410. Behind a redirect or a list, a player may know a way that is not known here, so a 404 there is unsure. It has to come twice, ten minutes apart. And a limit cannot be the cause of the second one:
  1. The same server first gives one stream more in a row than the account allows at the same time, or six when the account does not tell. So at that pace a closed connection is always free again.
  2. Each question then comes later after a stream than those streams did, and at least a minute.
  3. After at most twenty questions, a channel that worked still works at the first attempt.
- **One contradiction is enough to believe nothing.** When a channel that worked is said to be gone, or half of those that were gone come back, no channel of that provider is dead. From then on no time is spent on proof: the pause is looked for once, to find the channels that work, and the rest is asked for and called unsure. Without a channel that works at the same server there is no proof either. What remains is a server that says 404 to everything twice, the second time wholly between the last stream and the proof after it.
- **A name that does not exist needs no channel that works**, because the answer comes from name servers, which know no limit. It counts only while other servers answer. Otherwise a cable that is out makes everything dead.
- **Every check ends.** A provider gets at most ten questions for each channel and 200 more, whatever it answers. The pause grows to five minutes at most, and a provider that needs more is left alone.
- **Silence is asked for in short.** The first time a channel gets five seconds to answer, and the second time all of `--timeout`. When twenty in a row stay silent then, the rest gets five seconds again. A channel that starts slowly is so found in the second round.
- **The pause is learned.** It starts at one second, doubles when a refusal turns out to come from the limit, and halves after twenty channels in a row that work.
- **The same film for two channels is a notice.** A film that says that there are too many connections looks like a channel. It shows when two channels with different names give the same bytes, end at the same address after a redirect, or give the same segment. A provider that starts every stream with the same announcement is then called unsure, which removes nothing.
- **Doubles have the same address and the same options.** Every line of a channel and every attribute counts, also those that are not known here, except the name, logo, number, group and guide, which only describe.
- **Cookies live for one attempt**, and go back only to the server that set them.
- **Doubles by name are shown and not removed.** Equal names are used for other countries and time shifts, so the guide or the group has to agree as well, and even then it is a guess.
- **`clean` asks nobody.** It uses the last check, which may not be older than a day.
- **The user agent is the name of this program.** Some providers only answer to a player they know: `--user-agent` is there for who wants that.
- **Proxies in the environment are not used**, because the address of a server could not be judged before connecting.

## Deviations

- **No confirmation and no `--yes`.** Nothing is ever written over, unless `--force` names an output file that exists. The list itself is never replaced.
- **No audit trail on disk.** `--verbose` shows every answer. A file with everything that somebody watches has no place on a disk without being asked for.

## Done

- Against a provider that allows one connection, and refuses in each of the known ways, no working channel is called dead, for connections that count up to five minutes. Each dead one is found, except where 404 is also the answer to a stream too many.
- `clean` changes no byte of what it keeps.
- No login in any output, error, or file of its own.
- Every option, exit code and JSON field is documented and tested.
