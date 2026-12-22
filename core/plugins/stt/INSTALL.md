# Installing the `stt` plugin

## Purpose & Contents

What a host needs before `stt` runs. The code and its tests say how it works. `stt` is a singleton for alcor: it keeps Claude Code's dictation hot in a container and turns audio into text for Houston.

## The host

- **User.** The singleton runs as its own user, `awm-stt`, with `/var/lib/awm/stt` as its state folder, as the other singletons do.
- **Docker.** The user has a rootless Docker of its own, and its unit sets `DOCKER_HOST` to that socket. `stt` runs `docker run` and `docker rm`, and nothing needs the host's Docker or any group of it.
- **Image.** Build `image/` once on that Docker: `docker build -t awm-stt:latest image`. The tag is `STT_IMAGE`. The build installs one pinned Claude Code version, and the container runs with 1 CPU and 1 GB.
- **Sign-in.** `$STT_STATE/claude` is the container's own Claude config folder, which holds its claude.ai sign-in. It belongs to the singleton's user, mode 0700, and nothing else mounts it. The sign-in ends about a month after it is made, and use does not renew it. Renew it with `claude auth login` in a container run from the image with that folder mounted as `/claude` and `CLAUDE_CONFIG_DIR=/claude`. Houston tells the page when it has ended.
- **State.** `$STT_STATE/audio` holds the pipe that carries audio to the container. `STT_STATE` defaults to the plugin's `AWM_DIR`.
- **Network.** The container reaches Anthropic, which transcribes the audio. Nothing else leaves the host.

## Settings

| Variable | Default | Meaning |
|---|---|---|
| `STT_IMAGE` | `awm-stt:latest` | the image |
| `STT_STATE` | `$AWM_DIR` | holds `claude/` and `audio/` |
| `STT_DOCKER_USER` | none | `--user` of the container, for a Docker that is not rootless |

## Check

`awm stt status` answers `ready`, `busy`, `signed_in_until`, `restarts` and `last_error`.
