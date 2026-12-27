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
m3uprune
```

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
