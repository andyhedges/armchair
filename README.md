<img src="gui/assets/icon.svg" width="96" alt="">

# Armchair Remote

Control an LG webOS TV from your computer, with a desktop app or the `armchair`
command.

- See what is on now, or browse the whole TV guide as a timeline, even while the
  TV is off
- Change channel, volume, input and app
- Use a full on-screen remote, with a touchpad for the TV's pointer, and type on the TV
  with your keyboard
- See and save pictures of what the TV is showing
- Turn the TV on and off
- Control a Sonos directly, if it plays the TV's sound

This is an independent project, not made or endorsed by LG or Sonos.

## Install

You need a recent [Rust](https://rustup.rs).

**macOS** (also needs Apple's command line tools: `xcode-select --install`)

```sh
./gui/package.sh
cp -R "target/Armchair Remote.app" /Applications/
```

The app is signed only for the Mac that built it. macOS asks whether it may find
devices on your network, which it needs to do. It may ask again after an update.

**Linux** (on Debian and Ubuntu, first install
`build-essential pkg-config libssl-dev`)

```sh
./gui/install-linux.sh
```

This adds the app to your applications menu.

**Windows**

```sh
cargo build --release --locked -p lgtv-gui
```

This makes `target\release\armchair-remote.exe`.

**Just the command**, on any system

```sh
cargo install --locked --path .
```

### Updates

The app keeps itself up to date. Every hour it looks for a new
[release](https://github.com/andyhedges/armchair/releases), which takes over the
next time you quit. To have it at once, click **Update** when that appears.

This needs a Mac with Apple silicon, or Windows or Linux on a 64-bit Intel or AMD
processor, and an app in a folder that you can change. The `armchair` command does
not update itself.

## Pair with your TV

Turn the TV on and have its own remote ready. Open the app, choose your TV, and
accept the request that appears on the TV. To do this with the command instead,
run `armchair pair`.

The app and the command share their settings, so you only need to pair once per
computer.

If the TV is not found, check that it is on the same network and that no firewall
is in the way, or type its IP address.

To be able to turn the TV on, enable **Mobile TV On** or turning on by Wi-Fi in
its settings. The name and place vary by model.

## Use the command

```sh
armchair status
armchair guide              # what is on now
armchair guide 101          # one channel's schedule
armchair channel 101
armchair volume up          # or down, 20, +5, -5
armchair input              # list inputs; add a name to switch
armchair app netflix
armchair press home left enter
armchair off
```

`armchair help` lists everything.

## Speakers

| What plays the sound | Volume control |
|---|---|
| The TV | Full |
| A Sonos | Full, on the Sonos itself |
| Any other external speaker | Up, down and mute, as the TV cannot tell its level |

The first volume step shows which Sonos belongs to the TV: the one that moves. If
it gets this wrong, or the speaker has changed, run `armchair speaker detect`. For a
Sonos whose volume the TV cannot change, run `armchair speaker <address>`.

## Privacy

There is no account and no tracking. The app talks to your TV and Sonos over your
own network. It uses the internet only to download:

- channel logos, from the server that the TV names
- programme descriptions, from GitHub. The TV only describes what is on now, so the
  rest come from [Freeview-EPG](https://github.com/dp247/Freeview-EPG), a free
  listing of UK television for personal use. The app gets the whole listing, a few
  megabytes, at most every six hours and only while you look at the timeline
- new versions of the app, from GitHub

None of them is told what you watch. The TV guide, the descriptions and the logos are
kept in your computer's cache folder, in `lgtv`, so that they show as soon as the
app opens. They are safe to delete.

Pairing gives your computer a key that controls the TV. It is kept in
`~/.config/lgtv/config.json`, so do not share that file.

## What has been tested

Developed with one TV: a 2016 LG UH750V (webOS 3.4) on Freesat.

- **macOS:** in regular use.
- **Linux:** passes all tests. The app has run and connected to the TV, but only
  on a virtual X11 screen.
- **Windows:** passes all tests, but the app has not been used on a real PC.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

GitHub runs these checks on Linux, Windows and macOS for every push to `main` and
every pull request. To get programs for all three without a release, run the **Build**
workflow from the Actions tab and download them from the run's page within 14 days.

### Releases

Versions follow [semantic versioning](https://semver.org). To release, run the
**Release** workflow from the Actions tab and choose what has changed since the last
one:

- **patch**: only fixes
- **minor**: something new
- **major**: something that people rely on works differently, or is gone
- **as it is**: release the version in `Cargo.toml`, for the first release

It tests and builds everything, and only then saves the new version in `Cargo.toml`,
tags it and publishes the programs, listing the commits since the last release.

The tests use simulated devices, so they need no TV and change nothing.

- `src`: the library, and the `armchair` command in `main.rs`
- `gui`: the desktop app

## Licence

[MIT](LICENSE)

Built copies also contain other people's software, whose licences are built in
too. To read them, click **?** in the app or run `armchair licences`. After changing
dependencies, run `./licenses.sh` to update them.
