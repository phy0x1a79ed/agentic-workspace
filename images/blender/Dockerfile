FROM debian:bookworm-slim
LABEL version="5.3.1-1" \
      description="Blender 5.3.1 without a display (Cycles and EEVEE), and python3 with numpy, scipy, trimesh, pillow and bpy's own modules"
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl xz-utils libegl1 libgl1 libgl1-mesa-dri libgomp1 libice6 libsm6 \
      libx11-6 libxfixes3 libxi6 libxkbcommon0 libxrender1 libxxf86vm1 \
    && rm -rf /var/lib/apt/lists/*
RUN set -e; cd /tmp; base=https://download.blender.org/release/Blender5.3; tar=blender-5.3.1-linux-x64.tar.xz; \
    curl -fsSO $base/$tar; curl -fsS $base/blender-5.3.1.sha256 | grep " $tar\$" | sha256sum -c; \
    mkdir /opt/blender; tar -xJf $tar -C /opt/blender --strip-components=1; rm $tar; \
    py=$(ls /opt/blender/5.3/python/bin/python3.*); \
    ln -s /opt/blender/blender /usr/local/bin/blender; ln -s $py /usr/local/bin/python3; ln -s $py /usr/local/bin/python; \
    $py -m ensurepip; \
    $py -m pip install --no-cache-dir --upgrade-strategy only-if-needed scipy==1.18.1 trimesh==5.2.6 pillow==13.0.0
