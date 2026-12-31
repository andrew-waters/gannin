---
title: Remote settings
description: Every option in Settings › Remote, which lets paired iPhones see your sessions and answer them.
sidebar:
  order: 4
---

Settings › Remote is where you let an iPhone running Gannin Remote see this Mac's Claude Code sessions and answer them. It is off until you turn it on. For setup and what the phone can do, see [Control sessions from your iPhone](/docs/remote/iphone/). Every option here is kept on this Mac only.

## Remote control

| Option | Default | What it changes | Kept |
| --- | --- | --- | --- |
| Allow iPhones to control sessions | Off | Starts listening on the local network for paired phones, and advertises this Mac to them. Turning it off disconnects every phone. | This Mac |
| Name on the network | This Mac's name | The name phones see and find this Mac by. Changing it restarts listening. | This Mac |
| Port | 52417 | The port Gannin listens on. A phone on the same network finds it by itself; one reaching this Mac over a VPN needs it with the Mac's address. Changing it restarts listening, and phones given the old port by address need the new one. | This Mac |

Below them a line says whether Gannin is off, starting, or on with its port and how many phones are connected. If another app is using the port, it says so: choose another.

## Paired phones

| Option | Default | What it changes | Kept |
| --- | --- | --- | --- |
| Pair a Phone | None paired | Shows a code and a QR code that pair one phone. The code works once, for two minutes. Needs the switch above on. | This Mac |
| Revoke | Shown per phone | Removes the phone and disconnects it at once. It can't reach your sessions again until paired again. | This Mac |

Each paired phone is listed with when it was last seen.
