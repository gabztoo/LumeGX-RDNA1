// Draws the devices of the Controls page (assets/controls/*.png) and exports the outlines of
// their buttons to src/outlines.rs, so the highlights follow the drawing exactly.
// Run: node art/devices.cjs   (needs @resvg/resvg-js). Outlines are point lists, smoothed.
const fs = require('fs'), path = require('path');
const { Resvg } = require('@resvg/resvg-js');
const root = path.join(__dirname, '..');
const W = 474;
const flip = pts => pts.map(([x, y]) => [W - x, y]).reverse();
// Closed Catmull-Rom curve through the points.
const dense = (p, n = 6) => {
  const out = [], N = p.length, at = i => p[(i + N) % N];
  for (let i = 0; i < N; i++) for (let s = 0; s < n; s++) {
    const t = s / n, [a, b, c, d] = [at(i - 1), at(i), at(i + 1), at(i + 2)];
    out.push([0, 1].map(k => .5 * (2 * b[k] + (c[k] - a[k]) * t + (2 * a[k] - 5 * b[k] + 4 * c[k] - d[k]) * t * t + (3 * b[k] - a[k] - 3 * c[k] + d[k]) * t * t * t)));
  }
  return out;
};
const outlines = {};
const line = pts => 'M' + pts.map(p => p.map(v => v.toFixed(2)).join(',')).join(' L') + ' Z';
const shape = (name, pts, smooth = 6) => { const d = smooth ? dense(pts, smooth) : pts; if (name) outlines[name] = d; return line(d); };
const body2 = left => shape(null, [...left, ...flip(left)]); // left half, top to bottom

const defs = `
${[1, 2, 4, 7, 12].map(n => `<filter id="b${n}" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="${n}"/></filter>`).join('')}
<linearGradient id="gloss" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#5a5a61"/><stop offset=".4" stop-color="#2b2b30"/><stop offset="1" stop-color="#101013"/></linearGradient>
<linearGradient id="trig" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#4d4d55"/><stop offset=".55" stop-color="#26262a"/><stop offset="1" stop-color="#0c0c0e"/></linearGradient>
<linearGradient id="btn" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#34343a"/><stop offset="1" stop-color="#0c0c0e"/></linearGradient>
<linearGradient id="rim" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#4a4a51"/><stop offset=".5" stop-color="#1d1d20"/><stop offset="1" stop-color="#0d0d0f"/></linearGradient>
<radialGradient id="dish" cx=".5" cy=".6" r=".6"><stop offset="0" stop-color="#46464c"/><stop offset=".75" stop-color="#232327"/><stop offset="1" stop-color="#131315"/></radialGradient>
<pattern id="dots" width="3.2" height="3.2" patternUnits="userSpaceOnUse" patternTransform="rotate(45)"><circle cx="1.6" cy="1.6" r=".62" fill="#000" opacity=".55"/><circle cx="1.6" cy="2.2" r=".4" fill="#fff" opacity=".12"/></pattern>`;
const svg = (box, extra, b) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box}"><defs>${defs}${extra}</defs>${b}</svg>`;
const both = f => f(0) + `<g transform="translate(${W},0) scale(-1,1)">${f(1)}</g>`;
const stick = (x, y, skirt) => `
<ellipse cx="${x + 2}" cy="${y + 8}" rx="40" ry="38" fill="#000" opacity=".5" filter="url(#b7)"/>
<circle cx="${x}" cy="${y}" r="33" fill="${skirt}"/><path d="M${x - 30},${y - 12} A32,32 0 0 1 ${x + 30},${y - 12}" fill="none" stroke="#fff" stroke-width="2" opacity=".18" filter="url(#b1)"/>
<circle cx="${x}" cy="${y}" r="28.5" fill="#09090a"/>
<circle cx="${x}" cy="${y}" r="26" fill="url(#rim)"/><circle cx="${x}" cy="${y}" r="24.4" fill="none" stroke="#08080a" stroke-width="2.6" stroke-dasharray="1.1 1.3" opacity=".7"/>
<circle cx="${x}" cy="${y}" r="26" fill="none" stroke="#6a6a72" stroke-width=".7" opacity=".6"/>
<circle cx="${x}" cy="${y}" r="18.5" fill="#0d0d0f"/><circle cx="${x}" cy="${y + .8}" r="17.4" fill="url(#dish)"/>
<path d="M${x - 14},${y + 11} A17.6,17.6 0 0 0 ${x + 14},${y + 11}" stroke="#fff" stroke-width="1.1" fill="none" opacity=".3"/>
<path d="M${x - 18},${y - 14} A23,23 0 0 1 ${x + 18},${y - 14}" stroke="#fff" stroke-width="2" fill="none" opacity=".2" filter="url(#b1)"/>`;
const volume = (d, hi, lo) => `<g clip-path="url(#c)">
<path d="${d}" transform="translate(0,-8)" fill="none" stroke="#000" stroke-width="22" opacity="${lo}" filter="url(#b7)"/>
<path d="${d}" transform="translate(0,3)" fill="none" stroke="#fff" stroke-width="5" opacity="${hi}" filter="url(#b2)"/>
<path d="${d}" fill="none" stroke="#fff" stroke-width="1.5" opacity="${hi}"/></g>`;

function xbox() {
  const left = [[237, 32.5], [200, 32.5], [165, 34], [130, 38], [104, 45], [88, 53], [81, 60], [75, 68], [68, 82], [61, 98], [52, 121], [44, 145], [36, 169], [28, 193], [22, 217], [17, 241], [15, 262], [15.5, 281], [19, 297], [27, 312], [40, 324], [54, 330.5], [62, 329], [76, 320], [92, 304], [104, 289], [116, 272], [128, 258], [140, 249.5], [152, 245.5], [170, 244.5], [204, 244.5]];
  const body = body2(left);
  const lb = shape('X_LB', [[72, 74], [77, 60], [86, 46], [99, 35], [116, 27.5], [136, 23.5], [156, 23], [172, 26.5], [186, 33.5], [166, 38], [140, 42], [114, 49], [92, 61]]);
  const lt = shape('X_LT', [[85, 49], [89, 36], [97, 24.5], [109, 16], [124, 11], [140, 9.5], [152, 12.5], [159, 20], [163, 30], [148, 31], [128, 33], [108, 39], [95, 47]]);
  shape('X_RB', flip(dense([[72, 74], [77, 60], [86, 46], [99, 35], [116, 27.5], [136, 23.5], [156, 23], [172, 26.5], [186, 33.5], [166, 38], [140, 42], [114, 49], [92, 61]])), 0);
  shape('X_RT', flip(outlines.X_LT), 0);
  const inner = shape(null, [[62, 328], [78, 312], [94, 293], [106, 276], [118, 264], [112, 276], [100, 293], [88, 307], [76, 319]]);
  const [dx, dy] = [181, 180];
  const arm = 'M-11,-30.5 A32.5,32.5 0 0 1 11,-30.5 L11,-11 L-11,-11 Z';
  const face = [[351, 139, 'A', '#6cc24a'], [382, 109.5, 'B', '#f0484f'], [321, 109, 'X', '#35a5f0'], [351, 79, 'Y', '#f5d327']];
  return svg('0 -6 474 346', `<clipPath id="c"><path d="${body}"/></clipPath>
<linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#535358"/><stop offset=".35" stop-color="#404045"/><stop offset=".7" stop-color="#2f2f33"/><stop offset="1" stop-color="#1c1c1f"/></linearGradient>
<radialGradient id="orb" gradientUnits="userSpaceOnUse" cx="12" cy="8" r="17"><stop offset="0" stop-color="#ffffff"/><stop offset=".7" stop-color="#f0f0f3"/><stop offset="1" stop-color="#c4c4ca"/></radialGradient>
<radialGradient id="sk" cx=".5" cy=".35" r=".7"><stop offset="0" stop-color="#26262a"/><stop offset="1" stop-color="#3c3c41"/></radialGradient>`, `
<path d="${body}" transform="translate(0,7)" fill="#000" opacity=".6" filter="url(#b4)"/>
${both(() => `<path d="${lt}" fill="url(#trig)" stroke="#0a0a0c" stroke-width=".8"/><path d="M95,31 C106,18 130,12 150,15.5" fill="none" stroke="#fff" opacity=".3" stroke-width="2.4" filter="url(#b1)"/>
<path d="${lb}" fill="#000" opacity=".75" filter="url(#b2)"/><path d="${lb}" fill="url(#gloss)" stroke="#0a0a0c" stroke-width=".8"/><path d="M86,51 C102,34 134,26 168,28" fill="none" stroke="#fff" stroke-width="1.8" opacity=".4" filter="url(#b1)"/>`)}
<path d="${body}" fill="none" stroke="#000" stroke-width="3" opacity=".6" filter="url(#b1)"/><path d="${body}" fill="url(#g)"/>
<g clip-path="url(#c)">
<ellipse cx="237" cy="70" rx="130" ry="34" fill="#fff" opacity=".08" filter="url(#b12)"/>
${both(() => `<ellipse cx="70" cy="200" rx="22" ry="80" fill="#fff" opacity=".08" filter="url(#b12)"/><path d="${inner}" fill="#0c0c0e" opacity=".85" filter="url(#b1)"/>`)}
<ellipse cx="237" cy="246" rx="100" ry="16" fill="#000" opacity=".55" filter="url(#b12)"/></g>
${volume(body, .32, .4)}
<circle cx="237" cy="64" r="19.4" fill="#000" opacity=".45" filter="url(#b1)"/><circle cx="237" cy="63" r="18" fill="#2a2a2e"/>
<g transform="translate(219.96,45.96) scale(1.42)"><path d="M4.102 21.033C6.211 22.881 8.977 24 12 24c3.026 0 5.789-1.119 7.902-2.967 1.877-1.912-4.316-8.709-7.902-11.417-3.582 2.708-9.779 9.505-7.898 11.417zm11.16-14.406c2.5 2.961 7.484 10.313 6.076 12.912C23.002 17.48 24 14.861 24 12.004c0-3.34-1.365-6.362-3.57-8.536 0 0-.027-.022-.082-.042-.063-.022-.152-.045-.281-.045-.592 0-1.985.434-4.805 3.246zM3.654 3.426c-.057.02-.082.041-.086.042C1.365 5.642 0 8.664 0 12.004c0 2.854.998 5.473 2.661 7.533-1.401-2.605 3.579-9.951 6.08-12.91-2.82-2.813-4.216-3.245-4.806-3.245-.131 0-.223.021-.281.046v-.002zM12 3.551S9.055 1.828 6.755 1.746c-.903-.033-1.454.295-1.521.339C7.379.646 9.659 0 11.984 0H12c2.334 0 4.605.646 6.766 2.085-.068-.046-.615-.372-1.52-.339C14.946 1.828 12 3.545 12 3.545v.006z" fill="url(#orb)"/></g>
<path d="M224,54 A16,16 0 0 1 250,54" fill="none" stroke="#fff" stroke-width="2" opacity=".5" filter="url(#b1)"/>
${[[204.5, 107.5], [269.5, 107.5]].map(([x, y]) => `<circle cx="${x}" cy="${y}" r="11.4" fill="#0a0a0b"/><circle cx="${x}" cy="${y}" r="10" fill="url(#gloss)"/>`).join('')}
<g stroke="#d6d6da" stroke-width="1.2" fill="none"><rect x="199.6" y="103" width="6.6" height="5.6" rx=".8"/><rect x="203" y="106.6" width="6.6" height="5.6" rx=".8" fill="#2a2a2e"/><path d="M265,104 h9 M265,107.5 h9 M265,111 h9"/></g>
<rect x="224.5" y="124" width="25" height="15.6" rx="7.8" fill="#0a0a0b"/><rect x="225.7" y="125.2" width="22.6" height="13.2" rx="6.6" fill="url(#gloss)"/><path d="M233,132 v3 h8 v-3 M237,133 v-5 M235,129.6 l2,-2 2,2" fill="none" stroke="#c8c8cd" stroke-width="1"/>
${stick(124, 107, 'url(#sk)')}${stick(292, 180, 'url(#sk)')}
<circle cx="${dx}" cy="${dy}" r="37" fill="#fff" opacity=".1"/><circle cx="${dx}" cy="${dy}" r="35.4" fill="#070708"/><circle cx="${dx}" cy="${dy}" r="32.6" fill="#1a1a1d"/>
<g transform="translate(${dx},${dy})">${[['#19191c', 0], ['#2b2b2f', 90], ['#4a4a50', 180], ['#2b2b2f', 270]].map(([c, a]) => `<path d="${arm}" transform="rotate(${a})" fill="${c}" stroke="#5c5c64" stroke-width=".8"/>`).join('')}<rect x="-11" y="-11" width="22" height="22" fill="#3a3a3f"/><path d="M-11,-11 h22 v22 h-22z" fill="none" stroke="#18181b" stroke-width=".7"/><path d="M-10,-30 A31,31 0 0 1 10,-30" fill="none" stroke="#fff" opacity=".45"/>
<g fill="#c9c9ce" opacity=".8"><path d="M0,-25.5 l3,4.6h-6z"/><path d="M0,25.5 l3,-4.6h-6z"/><path d="M-25.5,0 l4.6,-3v6z"/><path d="M25.5,0 l-4.6,-3v6z"/></g></g>
${face.map(([x, y, t, c]) => `<circle cx="${x}" cy="${y}" r="17" fill="#fff" opacity=".09"/><circle cx="${x}" cy="${y + .6}" r="16" fill="#060607"/><circle cx="${x}" cy="${y}" r="14.4" fill="url(#btn)"/><path d="M${x - 10},${y - 8} A13,13 0 0 1 ${x + 10},${y - 8}" fill="none" stroke="#fff" stroke-width="2" opacity=".35" filter="url(#b1)"/><text x="${x}" y="${y + 7}" font-family="Segoe UI" font-weight="700" font-size="19.5" text-anchor="middle" fill="${c}">${t}</text>`).join('')}`);
}

function dualsense() {
  const left = [[237, 40.5], [200, 41], [165, 43.5], [146, 47], [128, 50], [104, 51], [84, 53], [70, 58], [61, 66], [55, 78], [49, 94], [43, 110], [37, 130], [32, 150], [28, 170], [25, 192], [23.5, 214], [23, 238], [24, 258], [27, 280], [32, 296], [39, 307], [50, 315], [64, 319.5], [78, 321], [84, 319], [88, 308], [94, 294], [101, 277], [107, 261], [114, 246], [122, 235], [131, 228], [142, 224.5], [156, 224.5], [180, 226], [210, 226]];
  const body = body2(left);
  const lbPts = [[66, 66], [70, 54], [77, 46], [90, 40], [108, 37], [125, 37], [134, 41], [139, 50], [126, 54], [104, 55], [84, 58]];
  const lb = shape('P_LB', lbPts);
  const lt = shape('P_LT', [[75, 50], [77, 38], [84, 29], [95, 24], [109, 22], [120, 23.5], [127, 30], [130, 42], [114, 44], [94, 45], [83, 49]]);
  shape('P_RB', flip(outlines.P_LB), 0); shape('P_RT', flip(outlines.P_LT), 0);
  // The dark middle: from the touchpad's corners round the sticks and down inside the grips.
  const midL = [[152, 60], [153, 84], [156, 112], [156, 128], [147, 140], [139, 149], [127, 164], [117, 180], [108, 196], [100, 212], [93, 228], [86, 244], [80, 260], [75, 276], [70, 292], [66, 308], [58, 332], [90, 336], [150, 330], [200, 330]];
  const mid = shape(null, [[237, 60], ...midL, ...flip([[237, 60], ...midL]).slice(0, -1)]);
  const pad = 'M150,50.5 C190,42.5 284,42.5 324,50.5 C327,51 328,54 327.4,58 L315,120 C313,129 307,134 298,134 L176,134 C167,134 161,129 159,120 L146.6,58 C146,54 147,51 150,50 Z';
  const [dx, dy] = [98.5, 120], arm = 'M-8,-36.5 C-4,-38 4,-38 8,-36.5 C11,-35.5 12,-33 12,-30 L11.4,-18 C11.2,-15 9,-12.5 6.4,-10 L2.4,-6 C1,-4.6 -1,-4.6 -2.4,-6 L-6.4,-10 C-9,-12.5 -11.2,-15 -11.4,-18 L-12,-30 C-12,-33 -11,-35.5 -8,-36.5 Z';
  const face = [[375, 152.5, '<path d="M-6.5,-6.5 L6.5,6.5 M6.5,-6.5 L-6.5,6.5"/>', '#5f7fc4'], [407.5, 119.5, '<circle r="8"/>', '#c4555e'], [342.5, 119.5, '<rect x="-7" y="-7" width="14" height="14"/>', '#b765a4'], [375, 86.5, '<path d="M0,-8.4 L8.2,6 L-8.2,6 Z"/>', '#3d9c8c']];
  return svg('0 -6 474 346', `<clipPath id="c"><path d="${body}"/></clipPath>
<linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#eceef4"/><stop offset=".5" stop-color="#d8dbe5"/><stop offset="1" stop-color="#b3b7c6"/></linearGradient>
<linearGradient id="k" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#2c313d"/><stop offset=".45" stop-color="#20242e"/><stop offset="1" stop-color="#141720"/></linearGradient>
<clipPath id="u"><path d="M130,53 H344 V130 H130 Z"/></clipPath><linearGradient id="tp" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#eef0f6"/><stop offset="1" stop-color="#c9cdd9"/></linearGradient>
<linearGradient id="wb" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#f4f5fa"/><stop offset="1" stop-color="#c8ccd9"/></linearGradient>
<radialGradient id="sk" cx=".5" cy=".35" r=".7"><stop offset="0" stop-color="#191c25"/><stop offset="1" stop-color="#2b303c"/></radialGradient>`, `
<path d="${body}" transform="translate(0,7)" fill="#000" opacity=".65" filter="url(#b4)"/>
${both(() => `<path d="${lt}" fill="url(#trig)" stroke="#0a0a0c" stroke-width=".8"/><path d="M83,35 C92,27 108,24 121,28" fill="none" stroke="#fff" opacity=".3" stroke-width="2.4" filter="url(#b1)"/>
<path d="${lb}" fill="#000" opacity=".75" filter="url(#b2)"/><path d="${lb}" fill="url(#gloss)" stroke="#0a0a0c" stroke-width=".8"/><path d="M76,51 C90,42 110,39 130,41" fill="none" stroke="#fff" stroke-width="1.7" opacity=".45" filter="url(#b1)"/>`)}
<path d="${body}" fill="none" stroke="#000" stroke-width="3" opacity=".6" filter="url(#b1)"/><path d="${body}" fill="url(#g)"/>
<g clip-path="url(#c)">
${both(() => `<ellipse cx="40" cy="250" rx="18" ry="80" fill="#6b7186" opacity=".35" filter="url(#b12)"/><ellipse cx="92" cy="80" rx="34" ry="20" fill="#fff" opacity=".7" filter="url(#b12)"/>`)}
<path d="${mid}" fill="none" stroke="#5d6378" stroke-width="10" opacity=".5" filter="url(#b4)"/>
<path d="${mid}" fill="url(#k)"/><path d="${mid}" fill="none" stroke="#0a0c12" stroke-width="1.2"/>
<ellipse cx="237" cy="160" rx="60" ry="20" fill="#fff" opacity=".05" filter="url(#b7)"/></g>
${volume(body, .7, .14)}
<g clip-path="url(#u)"><path d="${pad}" fill="none" stroke="#2f6bff" stroke-width="8" opacity=".5" filter="url(#b2)"/><path d="${pad}" fill="none" stroke="#2f6bff" stroke-width="4.6"/></g>
<path d="${pad}" fill="url(#tp)"/><path d="${pad}" fill="none" stroke="#fff" stroke-width="1.2" opacity=".9"/><path d="M176,134 L298,134" stroke="#6b7186" stroke-width="1.4"/>
<ellipse cx="237" cy="137.5" rx="9" ry="1.6" fill="#fff" filter="url(#b1)"/><ellipse cx="237" cy="137.5" rx="4" ry="1.1" fill="#fff"/>
${both(() => `<rect x="126.6" y="60.8" width="10.4" height="21" rx="5.2" transform="rotate(-6 133 71)" fill="url(#wb)" stroke="#767c90" stroke-width="1.1"/>`)}
<g stroke="#767c90" stroke-width="1.2" fill="none"><path d="M131,56.6 v-4 M127,57.4 l-1.8,-3 M135,57.4 l1.8,-3"/><path d="M338,51.6 h7 M338,54.2 h7 M338,56.8 h7"/></g>
${[0, 90, 180, 270].map(a => `<g transform="translate(${dx},${dy}) rotate(${a})"><path d="${arm}" fill="url(#wb)" stroke="#8289a0" stroke-width="1.5"/><path d="M0,-30 L3.4,-25 L-3.4,-25 Z" fill="#8289a0"/></g>`).join('')}
${face.map(([x, y, g, c]) => `<circle cx="${x}" cy="${y + 1.2}" r="15.4" fill="#5d6378" opacity=".45" filter="url(#b1)"/><circle cx="${x}" cy="${y}" r="14.4" fill="url(#wb)" stroke="#8289a0" stroke-width="1.3"/><g transform="translate(${x},${y})" fill="none" stroke="${c}" stroke-width="2" stroke-linejoin="round" stroke-linecap="round">${g}</g>`).join('')}
${stick(164.5, 179.5, 'url(#sk)')}${stick(309.5, 179.5, 'url(#sk)')}
<g fill="#06070a">${[0, 1, 2, 3, 4, 5].map(i => `<circle cx="${222 + i * 6}" cy="148" r="1.8"/>`).join('')}${[0, 1, 2, 3, 4].map(i => `<circle cx="${225 + i * 6}" cy="154" r="1.8"/>`).join('')}</g>
<g transform="translate(221.4,163.4) scale(1.3)"><path d="M8.984 2.596v17.547l3.915 1.261V6.688c0-.69.304-1.151.794-.991.636.18.76.814.76 1.505v5.875c2.441 1.193 4.362-.002 4.362-3.152 0-3.237-1.126-4.675-4.438-5.827-1.307-.448-3.728-1.186-5.39-1.502zm4.656 16.241l6.296-2.275c.715-.258.826-.625.246-.818-.586-.192-1.637-.139-2.357.123l-4.205 1.5V14.98l.24-.085s1.201-.42 2.913-.615c1.696-.18 3.785.03 5.437.661 1.848.601 2.04 1.472 1.576 2.072-.465.6-1.622 1.036-1.622 1.036l-8.544 3.107V18.86zM1.807 18.6c-1.9-.545-2.214-1.668-1.352-2.32.801-.586 2.16-1.052 2.16-1.052l5.615-2.013v2.313L4.205 17c-.705.271-.825.632-.239.826.586.195 1.637.15 2.343-.12L8.247 17v2.074c-.12.03-.256.044-.39.073-1.939.331-3.996.196-6.038-.479z" fill="#fff" opacity=".3" transform="translate(0,.55)"/><path d="M8.984 2.596v17.547l3.915 1.261V6.688c0-.69.304-1.151.794-.991.636.18.76.814.76 1.505v5.875c2.441 1.193 4.362-.002 4.362-3.152 0-3.237-1.126-4.675-4.438-5.827-1.307-.448-3.728-1.186-5.39-1.502zm4.656 16.241l6.296-2.275c.715-.258.826-.625.246-.818-.586-.192-1.637-.139-2.357.123l-4.205 1.5V14.98l.24-.085s1.201-.42 2.913-.615c1.696-.18 3.785.03 5.437.661 1.848.601 2.04 1.472 1.576 2.072-.465.6-1.622 1.036-1.622 1.036l-8.544 3.107V18.86zM1.807 18.6c-1.9-.545-2.214-1.668-1.352-2.32.801-.586 2.16-1.052 2.16-1.052l5.615-2.013v2.313L4.205 17c-.705.271-.825.632-.239.826.586.195 1.637.15 2.343-.12L8.247 17v2.074c-.12.03-.256.044-.39.073-1.939.331-3.996.196-6.038-.479z" fill="#05060a" stroke="#6d7484" stroke-width=".45" stroke-linejoin="round"/></g>
<rect x="226" y="201" width="22" height="6" rx="3" fill="#4a4f5c" stroke="#06070a" stroke-width="1.3"/><rect x="233" y="221" width="8" height="1.8" rx=".9" fill="#06070a"/>`);
}

// A right-handed ergonomic gaming mouse from above.
function mouse(side_buttons) {
  const body = shape(null, [[108, 33], [86, 34], [66, 39], [53, 49], [47, 66], [45, 86], [42, 104], [38, 124], [35.5, 146], [33.5, 168], [32, 190], [32, 213], [34, 238], [41, 266], [54, 293], [76, 311], [106, 317], [136, 312], [160, 295], [174, 269], [178, 240], [175, 212], [169, 188], [165, 164], [166, 140], [170, 114], [172, 88], [170, 66], [163, 50], [149, 39], [130, 34]]);
  const l = shape('M_1', [[98, 36], [84, 37], [68, 42], [56, 52], [50, 68], [49, 90], [52, 114], [55, 138], [56, 156], [57, 164], [70, 157], [84, 152], [98, 150], [99, 146], [99, 95], [99, 42]]);
  const r = shape('M_2', [[118, 36], [132, 37], [148, 42], [160, 52], [167, 68], [169, 90], [167, 114], [163, 138], [162, 156], [160, 163], [147, 157], [133, 152], [118, 150], [117, 146], [117, 95], [117, 42]]);
  const wheel = shape('M_3', [[108, 58], [114, 61], [116.4, 70], [116.6, 87], [116.4, 104], [114, 113], [108, 116], [102, 113], [99.6, 104], [99.4, 87], [99.6, 70], [102, 61]]);
  const s5 = shape('M_5', [[45, 109], [50, 111], [52.5, 124], [53.5, 142], [52.5, 153], [48, 157], [41, 157.5], [38.4, 152], [39.4, 136], [42, 118]]);
  const s4 = shape('M_4', [[41, 162], [49, 161.5], [53, 166], [52.5, 180], [50, 195], [46, 203], [40, 205], [35.6, 200], [35.4, 184], [37, 168]]);
  const ribs = Array.from({ length: 13 }, (_, i) => `<path d="M99,${61 + i * 4.4} h18" stroke="#000" stroke-width="1.8" opacity=".75"/><path d="M99,${62.5 + i * 4.4} h18" stroke="#fff" stroke-width=".7" opacity=".25"/>`).join('');
  const side = `<path d="M26,204 C60,218 58,272 76,322 L20,322 Z" fill="#111114"/><path d="M26,204 C60,218 58,272 76,322 L20,322 Z" fill="url(#dots)"/><path d="M38,210 C61,222 60,270 77,312" fill="none" stroke="#ff6a35" stroke-width="6" opacity=".55" filter="url(#b2)"/><path d="M38,210 C61,222 60,270 77,312" fill="none" stroke="url(#led)" stroke-width="2"/>`;
  return svg('0 0 210 340', `<clipPath id="c"><path d="${body}"/></clipPath><clipPath id="w"><path d="${wheel}"/></clipPath>
<linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#3a3a40"/><stop offset=".5" stop-color="#37373c"/><stop offset="1" stop-color="#19191c"/></linearGradient>
<linearGradient id="mb" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#5c5c64"/><stop offset=".25" stop-color="#45454b"/><stop offset="1" stop-color="#333338"/></linearGradient>
<linearGradient id="wh" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0c0c0e"/><stop offset=".45" stop-color="#6a6a72"/><stop offset="1" stop-color="#0c0c0e"/></linearGradient>
<linearGradient id="led" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ff9a66"/><stop offset="1" stop-color="#e8431c"/></linearGradient>`, `
${[['#08080a', 8, ''], ['#404046', 5, ''], ['#17171a', 5, 'stroke-dasharray="1.6 1.6"']].map(([c, w, x]) => `<path d="M108,42 C108,24 104,14 112,-6" fill="none" stroke="${c}" stroke-width="${w}" ${x}/>`).join('')}
<rect x="101" y="20" width="14" height="18" rx="3.5" fill="url(#gloss)" stroke="#08080a"/>
<path d="${body}" transform="translate(0,8)" fill="#000" opacity=".7" filter="url(#b4)"/>
<path d="${body}" fill="none" stroke="#000" stroke-width="3" opacity=".6" filter="url(#b1)"/><path d="${body}" fill="url(#g)"/>
<g clip-path="url(#c)">${side}<g transform="translate(212,0) scale(-1,1)">${side}</g><ellipse cx="107" cy="205" rx="30" ry="40" fill="#fff" opacity=".17" filter="url(#b12)"/></g>
${volume(body, .28, .45)}
${side_buttons ? [s5, s4].map(d => `<path d="${d}" fill="#000" opacity=".8" filter="url(#b1)"/><path d="${d}" fill="url(#mb)" stroke="#08080a" stroke-width="1.6"/>`).join('') + '<path d="M44,114 C42,126 41,138 40.6,150 M39.6,168 C38,178 37.6,188 38,198" fill="none" stroke="#fff" stroke-width="1.2" opacity=".35"/>' : ''}
${[l, r].map(d => `<path d="${d}" fill="url(#mb)" stroke="#070709" stroke-width="1.8"/>`).join('')}
<path d="M70,52 C62,62 60,86 65,122" fill="none" stroke="#fff" stroke-width="8" opacity=".17" filter="url(#b2)"/><path d="M148,52 C156,62 158,86 153,122" fill="none" stroke="#fff" stroke-width="6" opacity=".1" filter="url(#b2)"/>
<path d="M62,50 C72,42 86,39.5 97,39 M119,39 C132,39.5 146,42 155,50" fill="none" stroke="#fff" stroke-width="1.4" opacity=".4"/>
<rect x="99.5" y="36" width="17" height="114" fill="#0b0b0d"/>
<path d="${wheel}" fill="url(#wh)"/><g clip-path="url(#w)">${ribs}</g><path d="${wheel}" fill="none" stroke="#ff7a45" stroke-width="1.3"/>
<rect x="103" y="124" width="10" height="17" rx="4" fill="url(#gloss)" stroke="#000"/>
<g transform="translate(107,262)" fill="none" stroke="url(#led)" stroke-width="2.6" stroke-linejoin="round" stroke-linecap="round"><path d="M-10,-7 L0,3 L10,-7 M-10,2 L0,12 L10,2"/></g>`);
}

for (const [name, art] of Object.entries({ xbox: xbox(), dualsense: dualsense(), mouse: mouse(true), mouse3: mouse(false) })) {
  const w = +art.match(/viewBox="\S+ \S+ (\d+)/)[1];
  fs.writeFileSync(path.join(root, `assets/controls/${name}.png`), new Resvg(art, { fitTo: { mode: 'width', value: w * 2.5 }, font: { loadSystemFonts: true } }).render().asPng());
}
// The window modes: white, tinted by the launcher. Side by side, 64 by 48 each.
const monitor = (id, inside) => `<clipPath id="s${id}"><rect x="9.6" y="6.6" width="44.8" height="26.8" rx="2.6"/></clipPath>
<path d="M27.5,37 L25.8,43 L38.2,43 L36.5,37 Z" fill="#fff" opacity=".5"/><path d="M20.5,44 H43.5" stroke="#fff" stroke-width="2.6" stroke-linecap="round"/>
<rect x="6.3" y="3.3" width="51.4" height="33.4" rx="5.2" fill="#fff" fill-opacity=".07" stroke="#fff" stroke-width="2.4"/><g clip-path="url(#s${id})">${inside}</g>`;
const scene = `<rect x="9" y="6" width="46" height="28" fill="url(#sky)"/><circle cx="42.5" cy="14.5" r="4" fill="#fff"/>
<path d="M9,29 L20.5,16.5 L29,25.5 L35,20 L55,34 L9,34 Z" fill="#fff" opacity=".55"/><path d="M9,34 L9,31 C20,26.5 34,28 55,31.5 L55,34 Z" fill="#fff" opacity=".95"/>`;
const corner = (x, y, a) => `<g transform="translate(${x},${y}) rotate(${a})"><path d="M0,6.2 V0 H6.2 M.6,.6 L5.8,5.8" fill="none" stroke="#fff" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"/></g>`;
const modes = [
  // The picture to every edge, no frame of its own.
  scene,
  // Taking the whole screen over.
  `<rect x="9" y="6" width="46" height="28" fill="#fff" opacity=".13"/>${corner(14, 11, 0)}${corner(50, 11, 90)}${corner(50, 29, 180)}${corner(14, 29, 270)}`,
  // A window with its title bar, on the desktop.
  `<rect x="9" y="6" width="46" height="28" fill="#fff" opacity=".1"/><rect x="9" y="30.4" width="46" height="4" fill="#fff" opacity=".4"/>
<rect x="16" y="9.8" width="30" height="17.6" rx="2.4" fill="#fff" fill-opacity=".28" stroke="#fff" stroke-width="1.7"/><path d="M16,15 V12.2 A2.4,2.4 0 0 1 18.4,9.8 H43.6 A2.4,2.4 0 0 1 46,12.2 V15 Z" fill="#fff"/>
<g fill="#000"><circle cx="37" cy="12.4" r="1"/><circle cx="40.2" cy="12.4" r="1"/><circle cx="43.4" cy="12.4" r="1"/></g>`,
];
fs.writeFileSync(path.join(root, 'assets/controls/window-modes.png'), new Resvg(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 192 48"><defs><linearGradient id="sky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".12"/><stop offset="1" stop-color="#fff" stop-opacity=".42"/></linearGradient></defs>${modes.map((m, i) => `<g transform="translate(${i * 64},0)">${monitor(i, m)}</g>`).join('')}</svg>`, { fitTo: { mode: 'width', value: 768 } }).render().asPng());
let rs = '//! Outlines of the buttons drawn in `assets/controls`. Generated by `art/devices.cjs`.\n';
for (const [k, v] of Object.entries(outlines)) rs += `#[rustfmt::skip]\npub const ${k}: &[[f32; 2]] = &[${v.map(p => `[${p.map(n => n.toFixed(1)).join(', ')}]`).join(', ')}];\n`;
fs.writeFileSync(path.join(root, 'src/outlines.rs'), rs);
