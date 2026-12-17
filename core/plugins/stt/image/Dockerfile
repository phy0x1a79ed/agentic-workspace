# The dictation's Claude Code: a stand-in `arecord` that reads the audio the stt plugin writes
# into /audio/pcm, and nothing else the dictation does not need.
FROM node:22-slim
ARG CLAUDE_CODE_VERSION=2.1.352
RUN npm install -g @anthropic-ai/claude-code@${CLAUDE_CODE_VERSION} && npm cache clean --force
COPY arecord /usr/local/bin/arecord
RUN chmod 0755 /usr/local/bin/arecord && mkdir /work
WORKDIR /work
ENV CLAUDE_CONFIG_DIR=/claude ALSA_CONFIG_PATH=/dev/null DISABLE_AUTOUPDATER=1 TERM=xterm-256color
