# GnomeLink

A World of Warcraft addon and a program on the same PC talk to each other: key presses out, answers and **moving pictures** in.
A small Lua part for the addon and a Rust crate for the program. Windows only, for Retail, Forever and all kinds of Classic.

**Read this first.** Blizzard has not approved this. Their terms forbid programs that are "not expressly authorized", so using it
is at your own risk, and any patch can end it. GnomeLink never touches the game process, never presses keys in the game and cannot
run Lua code sent from outside. Please don't use it to get an advantage over other players, or to pass combat data out of the game.

This is version 0.x: commands may change, and there is no promise of support.

## What it looks like

In the addon, after `ADDON_LOADED`:

```lua
local link = ns.GnomeLink.New("GLEX", { data = "MyAddon_Data", saved = MyAddonDB })

link:SetState(x, y)                  -- numbers the program always knows
link:Event(1)                        -- arrives exactly once
link:Ask("hello", { name = "Gnome" }, function(answer) print(answer) end, function(reason) end)

local screen = link:Screen(frame, { width = 256, height = 256 })
screen:Start()
```

In the program:

```rust
let config = Config::new("GLEX", "MyAddon", game).picture(256, 256);
let link = Link::open(config, |ask| match ask.name.as_str() {
    "hello" => ask.done(&json!("Hello!")),
    _ => ask.fail("unknown"),
})?;

link.status();            // Connected, NoGame, RestartNeeded, NotVisible, ...
link.state();             // [x, y], empty when the connection is gone
link.events();
link.picture(&pixels);    // the newest picture, as often as you like
```

A complete example is in `example/` and `rust/examples/hello.rs`:

1. `cd rust` and `cargo run --release --example hello`
2. Restart WoW, because it only knows files that were there when it started.
3. Type `/gnomelink` in the game and move the mouse over the picture.

## How it works

| Way | How |
|---|---|
| Game to program | A line of colored squares, 2 pixels high, in the top left corner. The program reads it from the screen. |
| Answers to the game | Fonts. The width of each letter is one byte, and an addon can measure letters. |
| Pictures to the game | A ring of picture files, larger than what the game keeps in memory, so it reads each one again. |

The idea of using fonts comes from the addon Twinmap Forever. No code was taken from it.

## Good to know

- **Four letters** name your addon in `New` and in `Config`. Choose your own. Up to 16 addons can be connected at the same time.
- **Raise `protocol`** in both parts when an old program can no longer talk to a new addon. The status then says which one is too old.
- **Questions** wait for each other. An answer has room for about 22 KB of packed JSON.
- **Every look for an answer uses up a file name**, and there are about 6000 per start of the game. So don't ask all the time;
  let the program use `ask.progress` instead, or show things in the picture.
- **Pictures of different sizes** share the files of the largest one. `screen:SetPart(width, height)` shows only the upper left part, and with
  `true` as third value it swaps x and y, for wide pictures in high files. Before the first picture of a new size, call `link.renew_picture()`.
- **Pictures** are at most 2048 x 2048. The files need about 160 MB on the disk, whatever the size.
- **The line must be visible.** HDR, color filters and windows in front of the top left corner break the connection.
- **Reading the screen costs one refresh of the monitor**, and all programs that do it wait in the same line. Two programs that show
  pictures at the same time get half as many looks each.
- **In the background** the game may run with fewer frames per second, see its settings. Then fewer pictures arrive too.
- **Updates:** `update.rs` loads and installs new versions, but only if they are signed with your [minisign](https://jedisct1.github.io/minisign/) key.

## Measured in the real game

One PC (Ryzen 5600, RX 6600, 144 Hz), pictures of 256 x 384 from a source with 59.8 pictures per second, shown at double size, 42 seconds:

| What | Value |
|---|---|
| New pictures per second | 58.5 to 58.9 |
| Pictures in the wrong order, damaged or old | 0 of 2442 |
| From a signal in the game to its picture on the screen | 60 ms median, 72 ms for 95 % |
| Frames per second of the game | 145 instead of 148 |
| Written to the SSD | about 8 MB/s, up to 6 MB/s of that also without pictures |
| Sharpness | every pixel exact |

This was WoW: Forever. The other versions work too, but were not measured. Other PCs, slow drives and HDR are untested.

## Tests

`cargo test` runs the real Lua files in a small fake WoW against the real Rust code. For the real game:

```
cargo run --release --example bench -- install    then restart WoW and log in
cargo run --release --example bench               about 75 seconds
```

## License

MIT
