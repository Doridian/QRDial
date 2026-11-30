import sys, cv2, zxingcpp, numpy as np
exp = sys.argv[2:]
for k in range(4):
    f = f"{sys.argv[1]}/state{k}.png"
    img = cv2.imread(f, 0)
    z = [r.text for r in zxingcpp.read_barcodes(img)]
    oa = [cv2.QRCodeDetectorAruco().detectAndDecode(cv2.resize(img,None,fx=s,fy=s,interpolation=cv2.INTER_AREA))[0] for s in (0.5,0.75,1.0)]
    oc = [cv2.QRCodeDetector().detectAndDecode(cv2.resize(img,None,fx=s,fy=s,interpolation=cv2.INTER_AREA))[0] for s in (0.5,0.75,1.0)]
    # photo-ish: blur + noise + perspective
    h, w = img.shape
    src = np.float32([[0,0],[w,0],[w,h],[0,h]]); dst = np.float32([[w*.06,h*.03],[w*.95,0],[w,h],[0,h*.94]])
    warped = cv2.warpPerspective(img, cv2.getPerspectiveTransform(src,dst), (w,h), borderValue=255)
    noisy = np.clip(cv2.GaussianBlur(warped,(0,0),1.6) + np.random.default_rng(k).normal(0,18,warped.shape),0,255).astype(np.uint8)
    zp = [r.text for r in zxingcpp.read_barcodes(noisy)]
    print(f"state {k}: expect {exp[k] if k < len(exp) else '-'} | zxing {z} | cv-aruco {set(oa)} | cv-classic {set(oc)} | zxing photo-sim {zp}")
