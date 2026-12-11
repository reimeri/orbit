# Lucide icons

Official SVGs from [Lucide](https://github.com/lucide-icons/lucide), release 0.468.0,
pinned to commit `f12b0de177fbc2a6795e99be065887e72b237123` (`icons/`).
The two questionnaire icons (`message-circle-question-mark` and `message-circle-check`)
come from Lucide release 0.577.0. See `LICENSE` for the upstream ISC notice, supplemented with the Feather MIT
notice from Lucide commit `86d323875837015ddf74d044df1f4c09e99c6885`.

Only the icons used by Orbit are bundled and embedded at compile time; there are
no runtime downloads. `star-filled.svg` is the upstream `star.svg` with
`fill="currentColor"` for the selected favorite state. `book-open.svg` and `map.svg`
use a lighter stroke to match the model glyphs. The activity chart, panel launcher and outline/filled pin pair are Orbit glyphs. All other SVGs are unmodified.
The animated `loader-circle` uses the upstream arc proportions and round caps,
drawn as antialiased geometry so rotation does not resample a small bitmap.

Use the shared `crate::icons::Icon` component so SVGs inherit the enclosing
control's foreground color, including hover and disabled states. Standard inline
and menu icons are 16 px; compact disclosures are 12 px and rail icons are 24 px.
