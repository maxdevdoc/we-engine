"""World layout shared by the asset scripts (metres; x east, z south, lake to the north = -z, fire at 0,0)."""
import math

HALF = 110.0          # terrain covers [-HALF, HALF]^2
WATER = -0.5          # lake level (src/main.rs: WATER)
LAKE = (4.0, -54.0)   # lake centre
LAKE_R = (50.0, 41.0)


def smooth(a, b, x):
    t = min(1.0, max(0.0, (x - a) / (b - a)))
    return t * t * (3.0 - 2.0 * t)


def height(x, z):
    """Flat clearing around the camp, a lake basin to the north, rolling forest floor elsewhere."""
    dc = math.hypot(x, z - 3.0)
    hills = 2.2 * math.sin(x * 0.05 + 1.3) * math.cos(z * 0.043 + 0.4) + 1.1 * math.sin(x * 0.11 + z * 0.09) \
        + 0.5 * math.sin(x * 0.23 - z * 0.19 + 2.0)
    land = smooth(12.0, 42.0, dc) * (2.0 + 0.5 * hills + 0.035 * max(0.0, dc - 15.0))
    dl = math.hypot((x - LAKE[0]) / LAKE_R[0], (z - LAKE[1]) / LAKE_R[1])
    return -2.6 + (land + 2.6) * smooth(0.80, 1.0, dl)
