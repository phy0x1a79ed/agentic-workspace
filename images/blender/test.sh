set -e
python3 -c "
import scipy.spatial, trimesh
assert abs(trimesh.creation.box().volume - 1) < 1e-9"
for engine in CYCLES BLENDER_EEVEE; do
  blender -b --python-exit-code 1 --python-expr "
import bpy, scipy, trimesh
s = bpy.context.scene
s.render.engine = '$engine'
s.cycles.samples = 1
s.render.resolution_x = s.render.resolution_y = 64
s.render.filepath = '/tmp/$engine.png'
bpy.ops.render.render(write_still=True)"
  python3 -c "
from PIL import Image
lo, hi = Image.open('/tmp/$engine.png').convert('L').getextrema()
assert hi - lo > 20, 'blank render'"
done
