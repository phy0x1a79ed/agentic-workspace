#!/bin/bash
# Give this host's outsource provider a capped space: its jobs run as a user of their own, inside
# a slice of CPU and memory that yields to everything else, on a disk area of fixed size.
# Usage: setup.sh [cores] [mem_mb] [disk_gb], as the provider's user, who has sudo. Safe to rerun.
set -euo pipefail
cores=${1:-2} mem_mb=${2:-4096} disk_gb=${3:-15}
here=$(cd "$(dirname "$0")" && pwd)
root=/srv/outsource image=/var/lib/outsource-space.img lib=/usr/local/lib/outsource
command -v apptainer >/dev/null || { echo "install apptainer first" >&2; exit 1; }

id outsource-job >/dev/null 2>&1 ||
	sudo useradd --system --user-group --no-create-home --home-dir $root/home --shell /usr/sbin/nologin outsource-job

# Sparse, so the space takes only what it holds; `discard` gives freed blocks back. The provider
# keeps 2 % that no job can fill, for its own records of the job.
if [ ! -e $image ]; then
	sudo truncate -s "${disk_gb}G" $image.new
	sudo mkfs.ext4 -q -m 2 $image.new
	sudo tune2fs -u "$(id -un)" $image.new >/dev/null
	sudo mv $image.new $image
fi
sudo mkdir -p $root
grep -q " $root " /etc/fstab || echo "$image $root ext4 loop,discard,nosuid,nodev,nofail 0 2" | sudo tee -a /etc/fstab >/dev/null
sudo systemctl daemon-reload
mountpoint -q $root || sudo mount $root
sudo chown "$(id -u):outsource-job" $root
sudo chmod 750 $root
mkdir -p $root/work $root/env $root/held
sudo install -d -o outsource-job -g outsource-job -m 700 $root/home
sudo install -d -m 755 $root/tmp
mkdir -p $root/resolve
printf 'nameserver 1.1.1.1\nnameserver 8.8.8.8\n' | tee $root/resolve/resolv.conf >$root/resolve/stub-resolv.conf

sudo tee /etc/systemd/system/outsource.slice >/dev/null <<UNIT
[Unit]
Description=Outsource jobs, which yield to every other service

[Slice]
CPUQuota=$((cores * 100))%
CPUWeight=idle
IOWeight=1
MemoryMax=${mem_mb}M
MemorySwapMax=0
TasksMax=4096
UNIT
sudo systemctl daemon-reload
sudo install -D -m 755 "$here/job" $lib/job
sudo install -D -m 755 "$here/apptainer" $lib/apptainer

cat <<TOML
Set these in ~/.outsource/provider.toml, then restart outsource:
cpus = $cores
mem_mb = $mem_mb
work_dir = "$root/work"
apptainer = "$lib/apptainer"
isolated = true
[wrap]
cpus = "sudo $lib/job \$\$ {cmd}"
TOML
