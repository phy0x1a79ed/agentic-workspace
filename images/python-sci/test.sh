set -e
python3 - <<PY
import matplotlib.pyplot as plt, numpy, pandas, PIL, scipy.spatial, sklearn, trimesh
assert abs(trimesh.creation.box().volume - 1) < 1e-9
scipy.spatial.ConvexHull(numpy.random.rand(20, 3))
plt.plot([1, 2]); plt.savefig("/tmp/p.png")
PY
