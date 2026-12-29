# mako-collector

`mako-collector` turns the raw numbers of a computer into a `Snapshot` from `mako-model`.

## Why it exists

Mako reads its own computer, the agent reads the host it runs on, and SSH reads a host from outside. All three must
agree on what counts as a disk, a network interface or a busy process. This crate holds those rules once. It opens no
connection, so the agent can use it without the rest of Mako.

## What it holds

- **`Collector`** reads the computer it runs on.
- **`SCRIPT` and `Parser`** read a Linux or macOS host that has no agent. `SCRIPT` is a shell script that prints raw
  numbers, and `Parser` turns the lines into snapshots. `mako-sources` runs the script over SSH.
- **`inventory`** says what a computer is made of: its system, hardware and addresses, the installed software and the
  containers. `inventory.sh` prints that on Linux and macOS and `inventory.ps1` on Windows, and `parse` turns it into an
  `Inventory`. It gives no serial number and no other number that names one device. From a container it takes the name,
  the image, whether it runs and its ports, and never the environment, the command, the labels or the mounts. Podman
  gives only the containers of the user that runs the script. Docker Desktop on macOS and Windows gives its containers
  while it runs. An engine on another computer gives none. A UDP port that a program opened only to send stays out, and
  a program that the user of the script may not see is unknown, never its arguments.
- **`interfaces`** picks the network interfaces worth showing: the physical ones when there are any.
- **`computer_name`** gives the name of this computer without its domain.

It reads NVIDIA, AMD and Apple GPUs.

## Who uses it

`mako-agent`, `mako-monitor` and `mako-sources`.
