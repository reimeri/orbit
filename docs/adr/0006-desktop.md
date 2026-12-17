# 6. Track the lifetime of desktop resources

Desktop identifiers and buffers can be reused. Looking up the current
selection, notification or frame when an asynchronous operation finishes
can give the right kind of object but the wrong contents.

- **Clipboard and drops.** A paste targets the offer present at the keypress.
  If that offer expires, asking for another paste is safer than taking a
  replacement selection. A drop in progress can outlive the next drag. See
  [Wayland transfers](../../patches/winit/README.md).
- **Notifications.** A daemon can restart or reuse a notification ID before
  Orbit handles an old click. The sender, delivery order and matching
  activation token matter as well as the ID. A stale action must not open
  another conversation. See [delivery and focus](../notifications.md).
- **Rendering.** A screenshot requested during an update can otherwise
  capture stale primitives. Waiting for presentation can hang if Wayland
  withholds frame callbacks for an occluded window. See [capture ordering](../../patches/iced-winit/README.md).
  GPU resources also outlive individual draws: the [glyph atlas](../../patches/cryoglyph/README.md)
  must retain earlier uploads when it grows. Cloned iced pipelines share
  resizable targets, which is why the test renderer serializes GPU capture.

## What a passing check establishes

The headless test driver makes native Wayland rendering testable without a
desktop. It cannot verify the user's GPU, compositor focus policy or transfers
from a real clipboard owner. An installed-package check also exercises the
launcher and packaged resources, unlike a development build. See
[development](../development.md#choose-the-cheapest-useful-check) for which
check to run.

The AppImage is linked on Ubuntu rather than copying Nix-linked binaries
that need the store. A launcher-wide change to the library or command search
path could also change commands run by the agent. The [browser sandbox grant](../browser.md#ubuntu-appimage-and-apparmor)
is scoped to a fixed, administrator-installed helper rather than arbitrary
user-writable executables.
