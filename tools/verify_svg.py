import re, sys, subprocess, cv2, numpy as np, zxingcpp
d = sys.argv[1]; exp = sys.argv[2:]
import os; BACKING = int(os.environ.get("BACKING", "40"))
def rast(name):
    svg = open(f"{d}/{name}.svg").read()
    svg = re.sub(r'<g id="cut".*?</g>', '', svg, flags=re.S)
    svg = re.sub(r'<path id="index-mark"[^>]*/>', '', svg)
    clip = re.search(r'<clipPath id="clip-[a-z]+"><path clip-rule="evenodd" d="([^"]*)"', svg).group(1)
    svg = svg.replace('<g id="modules"', f'<path fill="white" fill-rule="evenodd" d="{clip}"/><g id="modules"')
    open(f"/tmp/_{name}.svg", "w").write(svg)
    subprocess.run(["rsvg-convert", "-d", "600", "-p", "600", "-o", f"/tmp/_{name}.png", f"/tmp/_{name}.svg"], check=True)
    im = cv2.imread(f"/tmp/_{name}.png", cv2.IMREAD_UNCHANGED)
    return im
ring, disk = rast("ring"), rast("disk")
assert ring.shape == disk.shape, (ring.shape, disk.shape)
def layer(base, im):
    a = im[..., 3:4] / 255.0
    g = cv2.cvtColor(im[..., :3], cv2.COLOR_BGR2GRAY)[..., None]
    g = np.where((im[..., 2:3] > 200) & (im[..., 1:2] < 80), 255, g)  # drop red cut lines
    return (base * (1 - a) + g * a)
for k in range(4):
    base = np.full(ring.shape[:2] + (1,), float(BACKING))
    out = layer(layer(base, ring), np.rot90(disk, -k).copy())[..., 0].astype(np.uint8)
    out = cv2.copyMakeBorder(out, 60, 60, 60, 60, cv2.BORDER_CONSTANT, value=BACKING)
    small = cv2.resize(out, None, fx=0.5, fy=0.5, interpolation=cv2.INTER_AREA)
    cv2.imwrite(f"{d}/svg_composite{k}.png", small)
    z = [r.text for r in zxingcpp.read_barcodes(small)]
    o = cv2.QRCodeDetectorAruco().detectAndDecode(small)[0]
    e = exp[k] if k < len(exp) else None
    print(f"svg state {k}: zxing {z} opencv {o!r}", "OK" if e in z and o == e else ("(unassigned)" if e in (None, "-") else "MISMATCH"))
