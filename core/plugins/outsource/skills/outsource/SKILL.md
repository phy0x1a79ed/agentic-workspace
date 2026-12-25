---
name: outsource
description: Run compute on whichever machine wins it, as easily as over ssh. On mizar, load it for anything heavier than a quick check (builds, test suites, renders, model fits, aligners). Covers the short `run` form, containers as input files, full offers, shared data and the shared vocabulary.
---

# outsource

## Purpose & Contents

This skill says when to send a job to the `outsource` tool and how to phrase it. Each verb's arguments and a worked example are in `outsource(verb="describe")`. Read that first. This file holds only the conventions the catalog cannot show.

## When

On mizar, send anything heavier than a quick check. On another node, send a job you expect to take over about 10 minutes or over 4 cores. Use `outsource` where you would type `ssh <node>`: the market picks the machine.

## Run one command

Use `run` first. It posts the job, waits up to 45 s, and returns the exit code and the end of the printed output. A longer job returns its promise id. Poll `status` with it.

`run` takes `command`, `files`, `out`, `dest`, `est`, `resources`, `clearance`, `internet` and `to`. They follow the rules under *Phrase the job*, with `files` for `requires` and `out` for `produces`. Use `offer` when you need typed outputs, scoring or a filter on providers.

## Bring the environment

A job carries its programs in a container, and the container is one of its input files. Never call a program by its path on one machine, and never ask what a machine has installed. Put one of these in `files` (or `requires`), and the job runs inside it:

- **A container others share**, by type: `{"type":{"tool":"python-sci","version":"1.0"}}` holds Python 3.13 with numpy, scipy, pandas, scikit-learn, matplotlib, pillow and trimesh. `{"type":{"tool":"blender","version":"5.3.1-1"}}` holds Blender 5.3.1 without a display, and python3 with numpy, scipy, trimesh and pillow.
- **Your own Docker image**, as a file. Run `docker save my-image:1 -o my-image.oci`. The name must end in `.oci`.
- **An apptainer image**, as a file whose name ends in `.sif`.
- **A public image**, by address: `docker://python:3.12-slim`. Name a fixed version, never `latest`. A provider keeps the first image it pulled under an address, so a tag that moves gives different programs on different machines.

A job runs in one container and is refused with two. The container must hold `bash`. The provider starts `bash` in it as soon as it wins the job, so a broken container fails before the job waits for cores. That failure is the job's result, and `error` names its cause.

A container file moves once per provider and is reused until the file changes. A changed file moves whole, so keep it small. To share one, add a recipe folder in `images/` of the awm repo, run `images/publish.sh <name>`, and list it here.

## Phrase the job

1. Give every path as an absolute path on your own node. The tool does not know your working directory. A call with `node=<node>` reads every path on that node.
2. Pass each git repo as its own entry in `requires`. A repo is identified by its HEAD commit and its uncommitted changes.
3. Put the container in `requires`, as in *Bring the environment*.
4. Write `protocol` against base names. Each material lands in the work dir under its base name.
5. Write every output inside the work dir, never inside a material. A material is a shared copy that later jobs reuse, and the provider looks for `produces` only in the work dir. Point build output there, for example `cargo build --manifest-path release/src/x/Cargo.toml --target-dir $PWD/target`.
6. List in `produces` only the files you need back, and give `dest` as the folder they land in. A folder brings its files.
7. Set `est` to the job's runtime alone on one mizar core, for example `"6h"`. The default is `40m`. Estimate it from what you know. Never run or time the job to find it.
8. Leave `bottleneck` out for a job limited by its cores. Set it to `["memory"]` or `["disk"]` only when memory bandwidth or disk speed is what limits the job.
9. Set `resources` to the size the job needs, for example `{"cpus":{"min":4,"max":16},"mem_mb":32000}`. A cpu range lets the provider grant what it can spare, and the job reads the grant from `$OUTSOURCE_CPUS`. A missing field takes its default.
10. Set `clearance` to what the work may use: 0 (default) any job, 1 research that may also use sockeye, 2 the lab's academic research that may also use the DRAC clusters fir, nibi and trillium.
11. Set `internet: true` only when the protocol itself downloads. Image pulls need no flag.
12. Post every job of a batch with no `to`. The market spreads a batch on its own. Use `to` only to name the one provider a job must run on, and `omit` or `place` to filter providers by property.
13. Poll `status` with the promise id. `life.doing` says what a job does before it runs, such as `pulling image` or `converting image`. A settled status carries the exit code, the end of the log, the run stats and the time of each leg.

## Shared reference data

- Type shared reference data, such as a database release, with `type` instead of a path. Every copy of a typed material has one id on every provider, so nobody moves it twice.
- Read `properties` before you type a material. Reuse an existing key. Add a key with `property_add` only when none fits, and give it a description.
- Run `prep` with `to` before a batch of jobs that need the same large material on another provider.
- Run a remote download as an `offer` with a typed output and `to`. The output stays at that provider for later offers.
- Register data you moved yourself, for example with Globus, with `import`. outsource moves data only with rsync.

## Scoring

`scoring` takes a preset name or weights over `time`, `utilization` and `time.spread`. `balanced` is the default. `fast` and `frugal` are the other seeds. `properties` lists every preset. Add one with `preset_add` only when none fits, and give it a description.

## Many similar jobs

Shard a suite into one offer per shard instead of one long job.

1. Put the shared inputs (container, repo, dependencies) in every offer's `requires`. The container moves once per provider. Run `prep` first for other large inputs.
2. Put a small kit folder in `requires` that holds one list file per shard and a runner script. Make the protocol `bash kit/run.sh <n>`.
3. Have the runner write its report (for example `junit.xml`) and its exit code into the work dir. Exit 0 when the shard ran, even if tests failed. A job that exits non-zero settles with its `error` and brings no `produces` back.
4. Give each shard its own `dest`, and post all shards before you poll.

## Nextflow

The `nf-outsource` plugin (metasmith) runs a workflow's tasks as offers. Set `plugins { id 'nf-outsource@0.1.0' }`, `process.executor = 'outsource'` and `outsource { node = '<this node>' }`. With no hint the market places each task. Steer a process with `ext.outsource = [to: '<provider>']`, or a closure over the task to spread it.

## Results

- A refused job says `To fix:` and the one change that lets a provider take it. Raise `clearance` only when the work truly fits that level.
- A job that ran and failed is the result. Its status carries `error` with the exit code and the end of its log. The market never runs it again. Fix the job and post it again.
- Re-posting an unchanged job returns the stored result, and `run` marks it `reused`. A file is identified by its path and modification time. A folder that is not a repo is identified by the names, sizes and modification times of everything under it.
- A very large plain folder makes every offer walk its tree. Type it, or make it a repo.
- Run `dispose` on large intermediate results when the work is done.
