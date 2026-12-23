# earbar

Battery and noise control for Nothing and CMF earbuds and headphones in [Waybar](https://github.com/Alexays/Waybar), with a small popup card.

<img src="docs/demo.gif" width="340" alt="The popup card: levels for both buds and the case, switching noise control modes, then the settings page with the bar icon choices">

<sub>Shown with the optional device pictures, which are © Nothing Technology Limited. See [Pictures](#pictures).</sub>

- Level of the emptier bud in the bar, hidden while nothing is connected
- Popup with left, right and case levels, in-ear state and noise control
- Changes show up at once: the buds push them, and connecting is picked up over D-Bus

Needs BlueZ, and a Wayland compositor with layer-shell for the popup (Hyprland, Sway, niri, KDE; not GNOME).

## Install

On Arch (x86_64), the ready-made package:

    curl -LO https://github.com/mrak-gg/earbar/releases/download/v0.3.2/earbar-0.3.2-1-x86_64.pkg.tar.zst
    sudo pacman -U earbar-0.3.2-1-x86_64.pkg.tar.zst

GitHub builds it from the source here for each [release](https://github.com/mrak-gg/earbar/releases). To build it yourself:

    git clone https://github.com/mrak-gg/earbar
    cd earbar/packaging && makepkg -si

Elsewhere, `cargo build --release`, then put `earbar` and `earbar-popup` from `target/release` in the same directory on your `PATH`.

## Waybar

```jsonc
"custom/earbuds": {
  "exec": "earbar waybar",
  "return-type": "json",
  "restart-interval": 5,
  "hide-empty-text": true,
  "on-click": "earbar popup toggle",
  "on-click-right": "earbar anc toggle"
}
```

and in `style.css`, with the import at the very top:

```css
@import url("file:///usr/share/earbar/waybar.css");

#custom-earbuds {
  padding: 0 8px 0 30px;                /* the icon is a background image, left of the number */
  background-repeat: no-repeat;
  background-position: 6px center;
  background-size: 18px 18px;
}
#custom-earbuds.icon-none { padding-left: 8px; }
```

Use `background-color` rather than `background` for the module, because `background` would remove the icon.

Add `"custom/earbuds"` to one of the module lists. Keep `restart-interval`: with several monitors, one copy of the module does the work and another takes over from it through a restart.

If the bar isn't at the top, add `--anchor left`, `right` or `bottom` to both `earbar waybar` and `earbar popup`.

CSS classes: `on`, `low` (20%), `critical` (10%), `charging`, `anc`, `transparency`, `no-number` and `icon-` plus the icon name. The current mode is available to `format` as `{alt}`.

## Pictures

earbar comes without pictures of the devices. "Get" in the settings downloads those of your model and colour from the [ear (web)](https://github.com/radiance-project/ear-web) repository to `~/.local/share/earbar/`; nothing is downloaded until you press it. They are Nothing's images, not ours and not covered by our license. Delete that folder to remove them.

Your own `left.png`, `right.png`, `case.png` or `single.png` (headphones) in `~/.config/earbar/` are used instead where they exist.

After a download, "photo" is also offered as a bar icon. It shows `~/.config/earbar/photo.png`, which a download only creates if it isn't there yet; delete it before "Get" to have it replaced. It needs one more rule, as Waybar can't look the file up itself:

```css
#custom-earbuds.icon-photo { background-image: url("../earbar/photo.png"); }
```

## Settings

The cog in the card's corner: bar icon (earbuds, headphones, stem, photo, dot, none), battery number in the bar, opening the card on connect, a notification at 20% battery, and whether the case is shown last or between the buds. They are kept in `~/.config/earbar/settings.json`. The stem and dot icons turn red while noise cancelling is on.

Run `earbar` for the other commands.

## Devices

| Device | Noise control | Tested |
|---|---|---|
| Nothing Ear (2) | all modes | yes |
| Nothing Ear, Ear (a), Ear (3), Ear (3a) | all modes | no |
| Nothing ear (1) | high, low, transparency | no |
| Nothing Ear (stick), Ear (open), CMF Clip Pro | none | no |
| CMF Buds Pro 2, Buds 2, Buds 2 Plus | all modes | no |
| CMF Buds Pro | high, mid, low, transparency | no |
| CMF Buds, Buds 2a | on, transparency | no |
| Nothing Headphone (1), (1) Pro, (a), CMF Headphone Pro, Neckband Pro | all modes | no |

"All modes" is high, mid, low, adaptive and transparency. The table follows ear (web)'s device data. Other devices that speak the same protocol are tried with all modes.

## Thanks

Huge shoutout to the [ear (web)](https://github.com/radiance-project/ear-web) team: RapidZapper, [Bendix](https://www.mrbrickstar.de/), [DerrenGoneDigital](https://twitter.com/DerrenDigital) and everyone who contributed. They worked out how these devices talk, and the protocol and device data here come from their project. If you want an equalizer, gestures or find-my-buds, use theirs.

The earbuds and headphones icons are from [Material Design Icons](https://pictogrammers.com/library/mdi/) (Apache-2.0).

## AI disclaimer

This project was written largely by an AI assistant (Claude), directed and tried out by a human. Only the Nothing Ear (2) has been tested on real hardware. Read the code before you rely on it, and please report what breaks.

## Not affiliated with Nothing

This is an unofficial, non-commercial hobby project. It is not affiliated with, authorised, sponsored or endorsed by Nothing Technology Limited or any of its affiliates.

"Nothing", "CMF", "Ear", the product names, logos, designs and all other trademarks and intellectual property of Nothing belong to Nothing Technology Limited or their respective owners. They are mentioned here only to say which devices this software works with. Apart from the Ear (2) images visible in the demo recording above, which belong to Nothing and are not covered by our license, this repository contains no Nothing software, firmware or product images. The optional picture download fetches product images from a third party, and only when you ask for it.

The software talks to your own device over Bluetooth. Use it at your own risk: it comes with no warranty, and the authors are not liable for any damage, as set out in sections 15 and 16 of the license.

If you represent Nothing and have a concern, please open an issue.

## License

[GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0-only), the same GNU license that ear (web) ships with.
