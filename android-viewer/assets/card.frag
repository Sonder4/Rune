#version 300 es
precision highp float;
// Native Android port from holo-card-3d, MIT, see holo-LICENSE
uniform vec2 u_offset;
uniform float u_alpha;

uniform vec2 u_res;
uniform vec2 u_cardSize;
uniform float u_dCam;
uniform float u_time;
uniform float u_yaw;
uniform float u_pitch;
uniform float u_hoverY;
uniform float u_holoGain;
uniform int u_bgMode;
uniform int u_transparent;
uniform int u_holoPattern;
uniform int u_materialPreset;
uniform int u_lightingPreset;
uniform vec3 u_studioCol;
uniform vec2 u_astroCenter;
uniform mat3 u_R;
uniform mat3 u_RT;
uniform vec4 u_glints[16];
uniform int u_glintCount;

uniform vec3 u_edgeBase;
uniform vec3 u_edgeSpec;
uniform vec3 u_metalTint;
uniform vec3 u_auraCol;
uniform vec3 u_sandCol1;
uniform vec3 u_sandCol2;
uniform vec3 u_seqCols[4];
uniform vec3 u_partCol1;
uniform vec3 u_partCol2;

uniform int u_propEnabled;
uniform int u_breakoutOn;
uniform vec2 u_propStart;
uniform vec2 u_propTip;
uniform vec3 u_propTint;
uniform float u_propGain;
uniform int u_motifKind;
uniform vec4 u_faceLock;

uniform sampler2D u_bg;
uniform sampler2D u_mid;
uniform sampler2D u_nearTex;
uniform sampler2D u_backTex;
uniform sampler2D u_farTex;
uniform int u_farOn;
uniform int u_tier; // 0 classic, 1 procedural reverse, 2 illustrated reverse
uniform vec4 u_nearInfo; // pivot UV, depth in card widths, swing in radians
uniform float u_lift;
uniform vec4 u_orbit[12]; // projected center, occlusion, heading
uniform sampler2D u_fg;
uniform sampler2D u_depthNorm;
uniform sampler2D u_aux;
uniform sampler2D u_fgBevel;
uniform sampler2D u_propMask;

out vec4 fragColor;

const float PI = 3.14159265;

float hash12(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

vec3 hash32(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973));
  p3 += dot(p3, p3.yxz + 33.33);
  return fract((p3.xxy + p3.yzz) * p3.zyx);
}

float sdRoundedBox(vec2 p, vec2 b, float r) {
  vec2 q = abs(p) - b + r;
  return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

vec3 spectral(float phase) {
  float p = phase * 2.0 * PI;
  return 0.5 + 0.5 * cos(p + vec3(0.0, 2.0944, 4.1888));
}

vec2 planeUV(float zPlane, vec3 oLoc, vec3 dLoc, float cw, float ch) {
  // Limit the relief displacement when viewing the print almost edge-on.
  if (u_tier != 0) zPlane *= smoothstep(0.0, 0.78, abs(oLoc.z) / u_dCam);
  float tp = (zPlane - oLoc.z) / (abs(dLoc.z) < 1e-4 ? -1e-4 : dLoc.z);
  vec2 p = oLoc.xy + tp * dLoc.xy;
  float comp = u_dCam / (u_dCam - zPlane);
  return vec2(0.5) + (p * comp) / vec2(cw, ch);
}

// Fast cellular Voronoi cracked-ice crystalline prism facets (evaluated only when active)
vec3 evalCrackedIce(vec2 uv, vec3 halfVec, float tiltShift) {
  vec2 g = uv * vec2(10.0, 13.0);
  vec2 cell = floor(g);
  float d1 = 8.0;
  float d2 = 8.0;
  vec2 bestId = cell;
  for (int dy = -1; dy <= 1; dy++) {
    for (int dx = -1; dx <= 1; dx++) {
      vec2 nc = cell + vec2(float(dx), float(dy));
      vec3 r = hash32(nc + 31.7);
      vec2 pt = nc + 0.14 + 0.72 * r.xy;
      float d = length(g - pt);
      if (d < d1) {
        d2 = d1;
        d1 = d;
        bestId = nc;
      } else if (d < d2) {
        d2 = d;
      }
    }
  }
  vec3 rCell = hash32(bestId * 2.13 + 19.4);
  vec2 nXY = (rCell.xy * 2.0 - 1.0) * 0.72;
  vec3 nLoc = normalize(vec3(nXY, sqrt(max(0.12, 1.0 - dot(nXY, nXY)))));
  vec3 nW = normalize(u_R * nLoc);
  float ndh = clamp(abs(dot(nW, halfVec)), 0.0, 1.0);
  float spec = pow(ndh, 7.5);
  float flash = smoothstep(0.32, 0.88, spec);
  float edge = exp(-pow((d2 - d1) / 0.036, 2.0)) * (0.28 + 0.85 * spec);
  vec3 prism = spectral(rCell.z * 2.4 + tiltShift * 1.9 + 0.45 * ndh);
  return prism * (0.08 + 0.92 * flash) + vec3(0.98, 0.99, 1.0) * (edge * 0.58 + pow(ndh, 24.0) * 0.55);
}

// Crisp high-contrast optical diffraction pattern shared by background & top-foil lamination
vec3 evalHoloPattern(vec2 uv, int patId, float tiltShift, vec3 halfVec, float aspect) {
  vec2 dAstro = (uv - u_astroCenter) * vec2(1.0, aspect);
  float angA = atan(dAstro.y, dAstro.x);
  float radA = length(dAstro);
  if (patId == 1) {
    // Crisp 9x12 mosaic prism squares (each tile shifts rainbow phase independently)
    vec2 g = uv * vec2(9.0, 12.0);
    vec2 tid = floor(g);
    vec2 tf = fract(g);
    float tileMask = smoothstep(0.0, 0.08, tf.x) * smoothstep(0.0, 0.08, 1.0 - tf.x)
                   * smoothstep(0.0, 0.08, tf.y) * smoothstep(0.0, 0.08, 1.0 - tf.y);
    float cph = hash12(tid + 7.13);
    float sh = pow(0.5 + 0.5 * cos(cph * 6.283 + u_yaw * 0.20 + u_pitch * 0.15), 2.2);
    vec3 col = spectral(cph * 1.9 + tiltShift * 1.8);
    float gridLine = (1.0 - tileMask) * 0.25;
    return col * (tileMask * (0.12 + 0.95 * sh)) + vec3(0.95, 0.98, 1.0) * gridLine;
  } else if (patId == 2) {
    // Flowing concentric cosmos vortex waves
    float wave = pow(0.5 + 0.5 * sin(radA * 32.0 - angA * 4.0 + u_yaw * 0.18), 2.3);
    vec3 col = spectral(radA * 2.1 - tiltShift * 1.5 + 0.18 * wave);
    return col * (0.10 + 0.95 * wave);
  } else if (patId == 3) {
    return evalCrackedIce(uv, halfVec, tiltShift);
  } else if (patId == 4) {
    // Bold diagonal brushed-foil rainbow ribbons + micro hairlines
    float diag = uv.x - uv.y * 1.35;
    float band = pow(0.5 + 0.5 * cos(diag * 24.0 + u_yaw * 0.22 + u_pitch * 0.12), 2.4);
    float brush = 0.72 + 0.28 * sin((uv.x * 95.0 + uv.y * 125.0) * PI);
    vec3 col = spectral(diag * 1.55 + tiltShift * 1.85);
    return col * (0.10 + 0.95 * band * brush);
  } else if (patId == 5) {
    // Crisp geometric diamond / argyle guilloche lattice
    float d1 = abs(sin((uv.x * 11.0 + uv.y * 14.5) * PI));
    float d2 = abs(sin((uv.x * 11.0 - uv.y * 14.5) * PI));
    float ridge = max(1.0 - smoothstep(0.0, 0.24, d1), 1.0 - smoothstep(0.0, 0.24, d2));
    float sweepMod = 0.35 + 0.65 * pow(0.5 + 0.5 * cos((uv.x * 5.0 - uv.y * 6.5) * PI + u_yaw * 0.18), 1.6);
    vec3 col = spectral(uv.x * 1.35 + uv.y * 1.10 + tiltShift * 1.7);
    return col * (ridge * sweepMod * 1.05);
  }
  // Default 0: Sharp 24-ray celestial starburst beams
  float rays = pow(0.5 + 0.5 * cos(angA * 24.0 + u_yaw * 0.14), 2.4);
  float micro = 0.76 + 0.24 * sin((uv.x * 110.0 + uv.y * 145.0) * PI + u_yaw * 0.14);
  vec3 col = spectral(angA / (2.0 * PI) + radA * 1.35 + tiltShift * 1.6);
  return col * (0.10 + 0.95 * rays * micro);
}

// Fast single-pass multi-depth 2x2 Voronoi 3D micro-sequins
vec3 evalQuicksandSequins(vec2 uv, vec2 grid, vec3 lightDir, vec3 halfVec, float ang) {
  vec2 grav = vec2(0.024 * sin(radians(u_yaw)), 0.019 * sin(radians(u_pitch)));
  vec2 guv = (uv + grav) * grid;
  vec2 baseCell = floor(guv - 0.5);
  vec3 acc = vec3(0.0);

  for (int dy = 0; dy <= 1; dy++) {
    for (int dx = 0; dx <= 1; dx++) {
      vec2 nc = baseCell + vec2(float(dx), float(dy));
      if (nc.x < 0.0 || nc.x >= grid.x || nc.y < 0.0 || nc.y >= grid.y) continue;
      vec3 r3 = hash32(nc + 17.3);
      if (r3.x < 0.08) continue;
      float speed = r3.y > 0.65 ? 2.0 : 1.0;
      float ph = r3.z * 2.0 * PI;
      float zShift = (r3.x - 0.5) * 0.35;
      vec2 center = nc + vec2(0.24 + 0.52 * r3.y, 0.24 + 0.52 * r3.z)
                  + grav * zShift * grid
                  + vec2(0.14 * sin(ang * speed + ph), 0.14 * cos(ang * speed + ph));
      vec2 delta = center - guv;
      float dist2 = dot(delta, delta);
      float rad = 0.09 + 0.07 * hash12(nc + 9.1);
      if (dist2 > rad * rad * 8.0) continue;
      float spot = exp(-dist2 / (2.0 * rad * rad));

      vec3 rn = hash32(nc * 3.17 + 41.0) * 2.0 - 1.0;
      rn.z = abs(rn.z) + 0.35;
      vec3 nWorld = normalize(u_R * normalize(rn));
      float spec = pow(clamp(abs(dot(nWorld, halfVec)), 0.0, 1.0), 34.0);
      float diff = 0.22 + 0.78 * clamp(abs(dot(nWorld, lightDir)), 0.0, 1.0);
      float br = diff * 0.36 + spec * 1.75;

      vec3 col = r3.y < 0.35 ? u_seqCols[0]
               : r3.y < 0.68 ? u_seqCols[1]
               : r3.y < 0.85 ? u_seqCols[2]
                             : u_seqCols[3];
      acc += spot * col * br * 1.15;
    }
  }
  return acc;
}

vec4 evalBespokeMotif(vec2 dp, float sizePx, float rotAngle, float tumblePhase, float seedId, float isSubBubble) {
  float cR = cos(rotAngle);
  float sR = sin(rotAngle);
  vec2 rp = vec2(dp.x * cR + dp.y * sR, -dp.x * sR + dp.y * cR);
  float foreshorten = 0.48 + 0.52 * abs(cos(tumblePhase));
  rp.y /= max(0.35, foreshorten);

  float aa = max(1.0, sizePx * 0.095);
  float fillA = 0.0;
  float rimGlow = 0.0;
  float gradT = 0.5;

  if (u_motifKind == 0) {
    if (isSubBubble > 0.5) {
      float r = length(rp);
      float rad = sizePx * 0.58;
      float ring = exp(-pow((r - rad) / max(1.1, sizePx * 0.14), 2.0));
      float hi = exp(-dot(rp - vec2(-rad * 0.38, -rad * 0.38), rp - vec2(-rad * 0.38, -rad * 0.38)) / max(1.0, pow(rad * 0.28, 2.0)));
      fillA = clamp(ring * 0.72 + hi * 0.85, 0.0, 1.0);
      rimGlow = hi * 0.9;
      gradT = 0.25 + 0.75 * hi;
    } else {
      float x = rp.x / max(sizePx * 1.15, 1.0);
      if (abs(x) <= 1.05) {
        float y = rp.y / max(sizePx * 0.38, 1.0) - 0.34 * (x * x);
        float profile = max(0.0, 1.0 - x * x);
        float d = (abs(y) - profile) * sizePx * 0.38;
        fillA = 1.0 - smoothstep(-aa, aa, d);
        rimGlow = exp(-(y * y) / 0.032) * profile * 0.55;
        gradT = clamp(0.5 + 0.5 * x, 0.0, 1.0);
      }
    }
  } else if (u_motifKind == 1) {
    vec2 q = abs(rp) / max(sizePx * 0.96, 1.0);
    if (q.x < 1.25 && q.y < 1.25) {
      float ast = pow(max(q.x, 1e-4), 0.56) + pow(max(q.y, 1e-4), 0.56);
      float d = (ast - 1.0) * sizePx * 0.75;
      fillA = 1.0 - smoothstep(-aa, aa, d);
      rimGlow = exp(-dot(q, q) * 9.0) * 0.65;
      gradT = clamp(0.5 + 0.5 * (rp.x - rp.y) / max(sizePx, 1.0), 0.0, 1.0);
    }
  } else if (u_motifKind == 2) {
    float x = rp.x / max(sizePx * 1.12, 1.0);
    if (abs(x) <= 1.08) {
      float y = rp.y / max(sizePx * 0.44, 1.0);
      float w = clamp(1.0 - x * x, 0.0, 1.0) * (0.64 + 0.36 * sin((x + 1.0) * 1.35)) * (1.0 - 0.14 * exp(-pow((x - 0.92) / 0.22, 2.0)));
      float d = (abs(y) - w) * sizePx * 0.44;
      fillA = 1.0 - smoothstep(-aa, aa, d);
      rimGlow = exp(-(y * y) / 0.045) * w * 0.35;
      gradT = clamp(0.5 + 0.5 * x, 0.0, 1.0);
    }
  } else if (u_motifKind == 3) {
    // Glowing diamond ember
    vec2 q = vec2(abs(rp.x) / max(sizePx * 1.15, 1.0), abs(rp.y) / max(sizePx * 0.45, 1.0));
    float d = (q.x + q.y - 1.0) * sizePx * 0.45;
    fillA = 1.0 - smoothstep(-aa, aa, d);
    rimGlow = exp(-dot(q, q) * 5.0) * 0.75;
    gradT = clamp(q.x, 0.0, 1.0);
  } else {
    // 6-armed crystal snowflake
    float r = length(rp);
    if (r < sizePx * 1.15) {
      float a6 = mod(atan(rp.y, rp.x) + PI / 6.0, PI / 3.0) - PI / 6.0;
      vec2 p6 = r * vec2(cos(a6), abs(sin(a6)));
      float arm = max(p6.x - sizePx, p6.y - sizePx * 0.11);
      float barb = max(abs(p6.x - 0.55 * sizePx - p6.y * 0.7) - sizePx * 0.08, p6.y - 0.38 * sizePx);
      float d = min(arm, barb);
      fillA = 1.0 - smoothstep(-aa, aa, d);
      rimGlow = exp(-(r * r) / max(1.0, pow(sizePx * 0.25, 2.0))) * 0.6;
      gradT = clamp(r / max(sizePx, 1.0), 0.0, 1.0);
    }
  }

  vec3 baseCol = mix(u_partCol1, u_partCol2, gradT);
  float shimmer = 0.72 + 0.28 * sin(u_time * 2.0 + seedId * 3.1 + tumblePhase);
  vec3 col = clamp(baseCol * (0.85 + 0.35 * shimmer) + vec3(0.98, 0.98, 1.0) * rimGlow * 0.42, 0.0, 1.0);
  return vec4(col, fillA);
}

void main() {
  float cw = u_cardSize.x;
  float ch = u_cardSize.y;
  float cornerR = 0.045 * cw;
  float tNorm = u_time / (2.0 * PI);
  float cyc = fract(tNorm);

  vec2 pxBase = vec2((gl_FragCoord.x-u_offset.x) - 0.5 * u_res.x, (u_res.y - (gl_FragCoord.y-u_offset.y)) - 0.5 * u_res.y);

  vec2 radNorm = pxBase / (u_res * 0.62);
  float vig = clamp(1.0 - 0.62 * pow(length(radNorm), 1.55), 0.08, 1.0);
  // Curated architectural gallery overhead cone + subtle lower plinth sheen
  vec2 spotUV = vec2(pxBase.x / max(u_res.x * 0.44, 1.0), (pxBase.y + u_res.y * 0.30) / max(u_res.y * 0.72, 1.0));
  float overheadCone = exp(-dot(spotUV, spotUV) * 1.55);
  float floorSheen = smoothstep(0.32 * ch, 0.62 * ch, pxBase.y) * exp(-pow(pxBase.x / max(cw * 1.35, 1.0), 2.0)) * 0.022;

  // Mode 0: True-black charcoal velvet studio with a whisper of theme tint (never muddy mid-tone blue)
  vec3 studioNeutral = mix(vec3(0.026, 0.028, 0.035), vec3(0.068, 0.072, 0.084), clamp(0.42 * vig + 0.58 * overheadCone, 0.0, 1.0));
  vec3 studioWhisper = u_studioCol * (0.14 + 0.24 * overheadCone) + u_auraCol * (0.028 * overheadCone);
  vec3 bgStudio = clamp(studioNeutral + studioWhisper + vec3(floorSheen), 0.0, 1.0);

  // Mode 1: Pure museum pitch obsidian (zero color cast)
  vec3 bgObsidian = clamp(
    mix(vec3(0.008, 0.009, 0.012), vec3(0.024, 0.026, 0.032), clamp(0.40 * vig + 0.60 * overheadCone, 0.0, 1.0)) + vec3(floorSheen * 0.55),
    0.0, 1.0
  );

  // Mode 2: Bright neutral gallery wall
  vec3 bgGallery = mix(vec3(0.872, 0.884, 0.906), vec3(0.960, 0.964, 0.974), clamp(0.45 * vig + 0.55 * overheadCone, 0.0, 1.0));
  vec3 backdrop = u_bgMode == 0 ? bgStudio : (u_bgMode == 1 ? bgObsidian : bgGallery);

  // Dual-lobe grounded contact shadow (tight core + soft penumbra)
  float shCy = 0.5 * ch + 0.095 * cw;
  float hoverScale = 1.0 - 0.14 * (-u_hoverY / max(0.013 * u_res.y, 1.0));
  vec2 shRad = vec2(cw * 0.44 * hoverScale, 0.056 * cw * hoverScale);
  vec2 shDelta = vec2(pxBase.x + u_yaw * (cw / 510.0) * 1.4, pxBase.y - shCy) / shRad;
  float shD2 = dot(shDelta, shDelta);
  float groundSh = (exp(-shD2 * 2.2) * 0.62 + exp(-shD2 * 0.72) * 0.38) * (u_bgMode == 2 ? 0.25 : 0.64);

  // Tight, restrained ambient card bounce directly behind the slab (zero neon fog)
  vec2 auraDelta = vec2(pxBase.x / (cw * 0.60), (pxBase.y - u_hoverY) / (ch * 0.56));
  float auraPulse = 0.82 + 0.18 * sin(2.0 * u_time);
  float aura = exp(-dot(auraDelta, auraDelta) / 0.62) * 0.13 * auraPulse;
  vec3 auraCol = u_auraCol * aura * (u_bgMode == 2 ? 0.0 : (u_bgMode == 1 ? 0.40 : 1.0));

  vec3 canvasCol = backdrop * (1.0 - groundSh) + auraCol;

  float trCardA = 0.0;
  vec3 trCardCol = vec3(0.0);
  vec3 trPropFlare = vec3(0.0);

  bool insideBox = abs(pxBase.x) <= cw * 0.68 && abs(pxBase.y - u_hoverY) <= ch * 0.68;
  if (insideBox) {
    vec3 lightDir = normalize(vec3(
      0.36 * cos(u_time) - 0.25 * sin(u_time) + 0.28 * sin(radians(u_yaw)),
      -0.42 + 0.14 * sin(2.0 * u_time) - 0.20 * sin(radians(u_pitch)),
      0.84
    ));
    vec3 lightLoc = normalize(u_RT * lightDir);
    vec3 halfCam = normalize(lightDir + vec3(0.0, 0.0, 1.0));

    vec3 dCam = normalize(vec3(pxBase.x, pxBase.y, -u_dCam));
    vec3 oLoc = u_RT * vec3(0.0, -u_hoverY, u_dCam);
    vec3 dLoc = u_RT * dCam;
    bool reverseSide = u_tier != 0 && oLoc.z < 0.0;
    if (reverseSide) {
      oLoc.xz *= -1.0;
      dLoc.xz *= -1.0;
      lightLoc.xz *= -1.0;
    }
    float matThick = u_materialPreset == 1 ? 1.85 : (u_materialPreset == 3 ? 1.14 : 1.0);
    float thickness = 0.036 * cw * matThick;
    if (u_tier != 0) oLoc.z -= thickness * 0.5;
    float invDlz = 1.0 / (abs(dLoc.z) < 1e-4 ? -1e-4 : dLoc.z);

    float t0 = -oLoc.z * invDlz;
    vec2 p0 = oLoc.xy + t0 * dLoc.xy;
    float sd0 = sdRoundedBox(p0, vec2(0.5 * cw, 0.5 * ch), cornerR);
    float aaW = max(1.1, cw / 450.0);
    float frontMask = 1.0 - smoothstep(-aaW, aaW, sd0);
    if (u_tier != 0 && (oLoc.z <= 0.0 || dLoc.z >= 0.0)) frontMask = 0.0;

    // Material preset parameters (0:SAR, 1:Acrylic, 2:CrackedIce, 3:EtchedFoil, 4:MatteVelvet, 5:CleanTCG)
    float matHolo = u_materialPreset == 1 ? 0.32 : (u_materialPreset == 2 ? 0.85 : (u_materialPreset == 3 ? 0.65 : (u_materialPreset == 4 ? 0.0 : (u_materialPreset == 5 ? 1.45 : 1.0))));
    float matSand = u_materialPreset == 0 ? 1.0 : (u_materialPreset == 1 ? 0.78 : (u_materialPreset == 2 ? 0.15 : 0.0));
    float matSeq  = u_materialPreset == 0 ? 1.0 : (u_materialPreset == 1 ? 1.85 : (u_materialPreset == 2 ? 0.30 : 0.0));
    float matEmboss = u_materialPreset == 1 ? 0.75 : (u_materialPreset == 2 ? 1.15 : (u_materialPreset == 3 ? 2.60 : (u_materialPreset == 4 ? 0.30 : (u_materialPreset == 5 ? 1.05 : 1.0))));
    float matMetal  = u_materialPreset == 1 ? 0.95 : (u_materialPreset == 2 ? 1.15 : (u_materialPreset == 3 ? 1.75 : (u_materialPreset == 4 ? 2.55 : 1.05)));
    float matPearl  = u_materialPreset == 1 ? 0.65 : (u_materialPreset == 2 ? 0.75 : (u_materialPreset == 3 ? 0.35 : (u_materialPreset == 4 ? 0.0 : (u_materialPreset == 5 ? 0.90 : 1.0))));
    float matGlass  = u_materialPreset == 1 ? 1.60 : (u_materialPreset == 2 ? 0.95 : (u_materialPreset == 3 ? 0.80 : (u_materialPreset == 4 ? 0.08 : (u_materialPreset == 5 ? 1.25 : 1.0))));
    bool useIceOverlay = (u_materialPreset == 2);

    // Lighting preset parameters (0:Gallery, 1:DramaticRim, 2:GoldenHour, 3:Moonlit, 4:SoftPastel)
    vec3 litKeyCol = u_lightingPreset == 1 ? vec3(0.96, 0.99, 1.05)
                   : (u_lightingPreset == 2 ? vec3(1.06, 0.96, 0.82)
                   : (u_lightingPreset == 3 ? vec3(0.86, 0.94, 1.07)
                   : (u_lightingPreset == 4 ? vec3(1.02, 1.00, 1.01) : vec3(1.0))));
    float litDiffBase = u_lightingPreset == 1 ? 0.76 : (u_lightingPreset == 2 ? 0.88 : (u_lightingPreset == 3 ? 0.84 : (u_lightingPreset == 4 ? 0.95 : 0.90)));
    float litDiffAmp  = u_lightingPreset == 1 ? 0.32 : (u_lightingPreset == 2 ? 0.20 : (u_lightingPreset == 3 ? 0.22 : (u_lightingPreset == 4 ? 0.10 : 0.16)));
    float litRimStr   = u_lightingPreset == 1 ? 0.48 : (u_lightingPreset == 2 ? 0.28 : (u_lightingPreset == 3 ? 0.34 : (u_lightingPreset == 4 ? 0.12 : 0.0)));
    vec3 litRimCol = u_lightingPreset == 1 ? mix(u_auraCol, u_sandCol2, 0.45)
                   : (u_lightingPreset == 2 ? vec3(1.00, 0.84, 0.48)
                   : (u_lightingPreset == 3 ? vec3(0.58, 0.82, 1.00)
                   : (u_lightingPreset == 4 ? vec3(1.00, 0.96, 0.99) : u_auraCol)));
    vec3 litSheenTint = u_lightingPreset == 1 ? vec3(0.88, 0.95, 1.05)
                      : (u_lightingPreset == 2 ? vec3(1.00, 0.93, 0.78)
                      : (u_lightingPreset == 3 ? vec3(0.84, 0.94, 1.00)
                      : (u_lightingPreset == 4 ? vec3(1.00, 0.98, 0.99) : vec3(0.92, 0.96, 1.0))));
    float litShadowStr = u_lightingPreset == 1 ? 0.56 : (u_lightingPreset == 2 ? 0.46 : (u_lightingPreset == 3 ? 0.52 : (u_lightingPreset == 4 ? 0.28 : 0.44)));

    float edgeAlpha = 0.0;
    vec3 edgeCol = vec3(0.0);
    if (u_tier != 0 && frontMask < 0.995) {
      // Continuous rounded slab, including rays parallel to the face at 90 degrees.
      vec3 ro = oLoc + vec3(0.0, 0.0, thickness * 0.5);
      vec3 span = vec3(cw, ch, thickness) * 0.5;
      vec3 inv = mix(vec3(1e6), 1.0 / dLoc, greaterThan(abs(dLoc), vec3(1e-6)));
      vec3 t1 = (-span - ro) * inv, t2 = (span - ro) * inv;
      vec3 lo = min(t1,t2), hi = max(t1,t2);
      float enter = max(lo.x,max(lo.y,lo.z)), leave = min(hi.x,min(hi.y,hi.z));
      if (enter <= leave) {
        vec3 hit = ro + enter * dLoc;
        for (int k=0; k<8; k++) {
          float dist = sdRoundedBox(hit.xy, span.xy, cornerR);
          if (dist < 0.2 || enter > leave) break;
          enter += dist;
          hit = ro + enter * dLoc;
        }
        edgeAlpha = 1.0 - smoothstep(0.0, aaW, max(enter - leave, sdRoundedBox(hit.xy, span.xy, cornerR)));
        float z = abs(hit.z) / thickness;
        float trim = smoothstep(0.30, 0.37, z) + 0.45 * exp(-z*z*900.0);
        float shine = pow(0.5+0.5*cos(hit.y/cw*5.0 + u_time*2.0), 6.0);
        edgeCol = mix(u_edgeBase*0.42, u_edgeSpec, trim*0.8) + u_metalTint*(0.12+0.46*shine);
      }
    } else if (frontMask < 0.995) {
      float tb = (-thickness - oLoc.z) * invDlz;
      float sdb = sdRoundedBox(oLoc.xy + tb * dLoc.xy, vec2(0.5 * cw, 0.5 * ch), cornerR);
      if (sdb <= aaW || sd0 <= aaW + thickness * 0.65) {
        vec2 edgeHitXY = vec2(0.0);
        float edgeHitS = 0.0;
        for (int s = 1; s <= 8; s++) {
          float fs = float(s) / 8.0;
          float sz = -thickness * fs;
          float ts = (sz - oLoc.z) * invDlz;
          vec2 ps = oLoc.xy + ts * dLoc.xy;
          float sds = sdRoundedBox(ps, vec2(0.5 * cw, 0.5 * ch), cornerR);
          float sm = 1.0 - smoothstep(-aaW, aaW, sds);
          float w = clamp(sm * (1.0 - edgeAlpha), 0.0, 1.0);
          edgeHitXY += ps * w;
          edgeHitS += fs * w;
          edgeAlpha = clamp(edgeAlpha + w, 0.0, 1.0);
        }
        if (edgeAlpha > 0.005) {
          vec2 nXY = sign(edgeHitXY) * smoothstep(vec2(cw * 0.42, ch * 0.42), vec2(cw * 0.5, ch * 0.5), abs(edgeHitXY));
          vec3 nEdge = normalize(vec3(nXY, 0.25 + 0.35 * (1.0 - edgeHitS)));
          vec3 hLocEdge = normalize(lightLoc - vec3(0.0, 0.0, -1.0));
          float ndotlE = clamp(dot(nEdge, lightLoc), 0.0, 1.0);
          float ndothE = clamp(dot(nEdge, hLocEdge), 0.0, 1.0);
          float grain = 0.88 + 0.12 * sin((edgeHitXY.x + edgeHitXY.y) * 0.55 + edgeHitS * 14.0);
          if (u_materialPreset == 1) {
            vec3 crystBase = mix(vec3(0.74, 0.82, 0.92), u_edgeSpec, 0.35);
            edgeCol = (crystBase * (0.48 + 0.52 * ndotlE) + vec3(0.96, 0.99, 1.0) * 1.05 * pow(ndothE, 24.0)) * (0.94 + 0.06 * grain) * (1.0 - 0.16 * edgeHitS);
          } else {
            edgeCol = (u_edgeBase * (0.45 + 0.65 * ndotlE) + u_edgeSpec * 0.85 * pow(ndothE, 18.0)) * grain * (1.0 - 0.28 * edgeHitS);
          }
        }
      }
    }

    vec3 cardCol = vec3(0.0);
    if (frontMask > 0.004 && reverseSide) {
      vec2 uv = 0.5 + p0 / vec2(cw,ch);
      vec2 q = p0 / cw;
      float r = length(q), a = atan(q.y,q.x);
      float sweep = exp(-65.0*pow(abs(q.x + 0.53*q.y - 0.6*sin(u_time) - lightLoc.x*0.45),2.0));
      float spokes = 0.5 + 0.5*cos(12.0*a+u_time*2.0);
      float line = abs(r-0.28-0.042*cos(12.0*a));
      float crest = exp(-320.0*line) + exp(-300.0*abs(r-0.36))
                  + exp(-200.0*abs(r-0.13-0.09*cos(4.0*a)))
                  + exp(-abs(sd0/cw+0.035)*400.0);
      vec3 ink = u_auraCol*0.13 + u_metalTint*(crest + 0.12*spokes);
      if (u_tier == 2) ink = texture(u_backTex, uv).rgb;
      float gold = smoothstep(0.24,0.85,max(ink.r,ink.g));
      float paper = clamp(dot(ink,vec3(0.30,0.59,0.11)),0.0,1.0);
      cardCol = ink * (0.80 + 0.14*lightLoc.z)
              + (0.09+0.55*gold)*u_holoGain*(1.0-0.78*paper*paper)*(sweep*u_edgeSpec + 0.42*spokes*spectral(2.4*r+0.3*lightLoc.x));
    } else if (frontMask > 0.004) {
      vec3 vLoc = -dLoc;
      vec3 hLoc = normalize(vLoc + lightLoc);
      vec2 ug = planeUV(0.0, oLoc, dLoc, cw, ch);

      // FRONT-TO-BACK 1: Foreground Embossed Frame
      vec3 fgAccCol = vec3(0.0);
      float fgAccA = 0.0;
      for (int fi = 0; fi < 2; fi++) {
        float zf = (fi == 0 ? 0.006 : 0.012) * cw;
        vec2 uf = planeUV(zf, oLoc, dLoc, cw, ch);
        float inFg = step(0.0, uf.x) * step(uf.x, 1.0) * step(0.0, uf.y) * step(uf.y, 1.0);
        vec2 ufc = clamp(uf, 0.0, 1.0);
        vec4 fgS = texture(u_fg, ufc); fgS.rgb /= max(fgS.a,0.0001);
        float fa = fgS.a * inFg;
        if (fa > 0.005) {
          vec3 fBev = texture(u_fgBevel, ufc).rgb;
          if (fi == 1) fa *= smoothstep(0.18, 0.45, fBev.r);
          vec2 fNxy = fBev.gb * 2.0 - 1.0;
          vec3 fn = normalize(vec3(fNxy, sqrt(max(0.08, 1.0 - dot(fNxy, fNxy)))));
          float fNdotL = clamp(dot(fn, lightLoc), 0.0, 1.0);
          float fNdotH = clamp(dot(fn, hLoc), 0.0, 1.0);
          vec3 iridFg = spectral(uf.x * 0.8 + uf.y * 1.1 + 0.022 * u_yaw + 0.015 * u_pitch);
          vec3 sheenTint = 0.62 * u_metalTint + 0.22 * u_edgeSpec + 0.16 * iridFg;
          vec3 fCol = fgS.rgb * (0.76 + 0.24 * fNdotL) + sheenTint * 0.42 * pow(fNdotH, 16.0);
          fCol = mix(fCol, 0.85 + (fCol - 0.85) / (1.0 + 1.5 * max(fCol - 0.85, 0.0)), step(0.85, fCol));
          if (fi == 0) fCol *= 0.86;
          fgAccCol = mix(fgAccCol, clamp(fCol, 0.0, 1.0), fa);
          fgAccA = clamp(fgAccA + fa * (1.0 - fgAccA), 0.0, 1.0);
        }
      }

      // FRONT-TO-BACK 2: Midground 3D Subject
      vec3 mLit = vec3(0.0);
      float mA = 0.0;
      float boM = 0.0;
      if (fgAccA < 0.99 || u_breakoutOn == 1) {
        vec2 um = ug;
        bool hitFound = false;
        if (abs(u_yaw) + abs(u_pitch) < 0.12) {
          float inMid = step(0.0, um.x) * step(um.x, 1.0) * step(0.0, um.y) * step(um.y, 1.0);
          vec4 dn0 = texture(u_depthNorm, clamp(um, 0.0, 1.0));
          hitFound = (dn0.g * inMid) > 0.01;
        } else {
          float zMidBase = -0.012 * cw;
          float zMidAmp = 0.064 * cw;
          float zStart = zMidBase + zMidAmp;
          float zEnd = zMidBase;
          float dzStep = (zEnd - zStart) / 11.0;
          float zLo = zEnd;
          float zHi = zStart;

          for (int i = 0; i <= 11; i++) {
            float zTest = zStart + float(i) * dzStep;
            vec2 ut = planeUV(zTest, oLoc, dLoc, cw, ch);
            float inUV = step(0.0, ut.x) * step(ut.x, 1.0) * step(0.0, ut.y) * step(ut.y, 1.0);
            vec2 dn = texture(u_depthNorm, clamp(ut, 0.0, 1.0)).rg;
            float zSurf = zMidBase + dn.r * zMidAmp;
            if (!hitFound && zTest <= zSurf && (dn.g * inUV) > 0.14) {
              hitFound = true;
              zLo = zTest;
              zHi = zTest - dzStep;
            }
          }
          if (hitFound) {
            for (int b = 0; b < 3; b++) {
              float zMidB = 0.5 * (zLo + zHi);
              vec2 ut = planeUV(zMidB, oLoc, dLoc, cw, ch);
              float inUV = step(0.0, ut.x) * step(ut.x, 1.0) * step(0.0, ut.y) * step(ut.y, 1.0);
              vec2 dn = texture(u_depthNorm, clamp(ut, 0.0, 1.0)).rg;
              float zSurf = zMidBase + dn.r * zMidAmp;
              if (zMidB <= zSurf && (dn.g * inUV) > 0.14) zLo = zMidB;
              else zHi = zMidB;
            }
            um = planeUV(0.5 * (zLo + zHi), oLoc, dLoc, cw, ch);
          }
        }

        if (hitFound) {
          float inMid = step(0.0, um.x) * step(um.x, 1.0) * step(0.0, um.y) * step(um.y, 1.0);
          vec2 umc = clamp(um, 0.0, 1.0);
          vec4 midTex = texture(u_mid, umc); midTex.rgb /= max(midTex.a,0.0001);
          mA = midTex.a * inMid;
          if (mA > 0.004) {
            vec2 mNxy = texture(u_depthNorm, umc).ba * 2.0 - 1.0;
            vec3 mNorm = normalize(vec3(mNxy, sqrt(max(0.05, 1.0 - dot(mNxy, mNxy)))));
            vec2 mAux = texture(u_aux, umc).gb;
            float mMetal = mAux.x;
            float mSarB = mAux.y;

            float halfLambert = clamp(0.5 * dot(mNorm, lightLoc) + 0.5, 0.0, 1.0);
            float diffGain = litDiffBase + litDiffAmp * halfLambert;
            float ndoth = clamp(dot(mNorm, hLoc), 0.0, 1.0);
            float ndotv = clamp(dot(mNorm, vLoc), 0.0, 1.0);

            float metalSpec = pow(ndoth, 28.0) * mMetal * 0.78 * matMetal;
            float metalBrushed = (0.5 + 0.5 * sin((um.x * 95.0 - um.y * 35.0) * PI + u_yaw * 0.1)) * mMetal * 0.14 * matMetal;
            float sarEmboss = clamp(0.42 + 0.58 * dot(mNxy, lightLoc.xy), 0.0, 1.0) * mSarB * 0.26 * matEmboss;
            float fresnel = pow(1.0 - ndotv, 3.2);
            vec3 pearlRim = spectral(um.x + um.y + 0.015 * u_yaw) * (fresnel * 0.22 * matPearl) * 0.55;
            vec3 litRim = litRimCol * (fresnel * litRimStr);

            vec3 propGleam = vec3(0.0);
            if (u_propEnabled == 1) {
              float pMask = texture(u_propMask, umc).r;
              if (pMask > 0.01) {
                vec2 pVec = u_propTip - u_propStart;
                float pLen2 = max(dot(pVec, pVec), 1e-4);
                float sAlong = dot(umc - u_propStart, pVec) / pLen2;
                vec2 pPerp = vec2(-pVec.y, pVec.x) / max(sqrt(pLen2), 1e-4);
                float diagOff = dot(umc - u_propStart, pPerp) * 0.24;

                float swT = clamp((cyc - 0.18) / 0.30, 0.0, 1.0);
                swT = swT * swT * (3.0 - 2.0 * swT);
                float swPos = mix(-0.18, 1.16, swT);
                float swEnv = smoothstep(0.16, 0.22, cyc) * (1.0 - smoothstep(0.45, 0.52, cyc));
                float dS = (sAlong + diagOff) - swPos;

                float bladeCore = exp(-(dS * dS) / 0.0036);
                float bladeHalo = exp(-(dS * dS) / 0.020);
                vec3 propPrism = spectral(sAlong * 1.4 + umc.x * 0.8 + 0.02 * u_yaw);
                float luma = dot(midTex.rgb, vec3(0.299, 0.587, 0.114));
                float inkKeep = smoothstep(0.05, 0.26, luma + 0.12 * mMetal);
                float subtleCatch = pow(ndoth, 22.0) * 0.14;
                propGleam = (
                  (vec3(1.0, 0.99, 0.97) * bladeCore * 0.54 + mix(u_propTint, propPrism, 0.32) * bladeHalo * 0.34) * swEnv
                  + u_propTint * subtleCatch
                ) * pMask * inkKeep * u_propGain * u_holoGain;
              }
            }

            mLit = midTex.rgb * (diffGain * litKeyCol)
                 + u_metalTint * (metalSpec + metalBrushed)
                 + vec3(sarEmboss)
                 + pearlRim
                 + litRim
                 + propGleam;
            mLit = mix(mLit, 0.85 + (mLit - 0.85) / (1.0 + 1.4 * max(mLit - 0.85, 0.0)), step(0.85, mLit));

            vec2 ufSh = planeUV(0.009 * cw, oLoc, dLoc, cw, ch) + lightLoc.xy * 0.018;
            float fgShA = texture(u_fg, clamp(ufSh, 0.0, 1.0)).a * step(0.0, ufSh.x) * step(ufSh.x, 1.0) * step(0.0, ufSh.y) * step(ufSh.y, 1.0);
            if (u_breakoutOn == 1) boM = texture(u_propMask, clamp(um, 0.0, 1.0)).g;
            mLit *= (1.0 - 0.18 * fgShA * (1.0 - boM));
          }
        }
      }

      // FRONT-TO-BACK 3: Deep Background + Holo + Quicksand
      vec3 bgWithSand = vec3(0.0);
      if (fgAccA < 0.99 && mA < 0.985) {
        vec2 ub = planeUV((u_tier != 0 ? -0.135 : -0.082) * cw, oLoc, dLoc, cw, ch);
        vec2 ubOs = clamp(vec2(0.5) + (ub - 0.5) / 1.07, 0.0, 1.0);
        vec3 bgCol = texture(u_bg, ubOs).rgb;
        if (u_farOn == 1) {
          vec2 uf = planeUV(-0.055*cw, oLoc, dLoc, cw, ch);
          vec4 farObj = texture(u_farTex, clamp(uf, 0.0, 1.0));
          bgCol = bgCol * (1.0-farObj.a) + farObj.rgb;
        }
        float rHoloMask = texture(u_aux, ubOs).r;

        float tiltShift = 0.016 * u_yaw + 0.012 * u_pitch;
        vec3 holoPatBg = evalHoloPattern(ubOs, u_holoPattern, tiltShift, halfCam, ch / cw);
        vec3 bgLit = bgCol + holoPatBg * (rHoloMask * 0.52 * u_holoGain * matHolo);
        if (useIceOverlay && u_holoPattern != 3) {
          bgLit += evalCrackedIce(ubOs, halfCam, tiltShift) * (rHoloMask * 0.42 * u_holoGain);
        }

        if (u_motifKind >= 0) {
          vec2 udMotif = planeUV(-0.044 * cw, oLoc, dLoc, cw, ch);
          for (int db = 0; db < 2; db++) {
            float fdb = float(db);
            float dirX = u_motifKind == 2 ? -1.0 : (u_motifKind == 1 ? 1.0 : 0.0);
            float dirY = (u_motifKind == 0 || u_motifKind == 3) ? -1.0 : 1.0;
            vec2 posUv = vec2(
              0.12 + 0.76 * fract(hash12(vec2(fdb, 11.3)) + tNorm * dirX + ((u_motifKind == 0 || u_motifKind == 3) ? 0.03 * sin(u_time + fdb * 2.0) : 0.0)),
              0.12 + 0.76 * fract(hash12(vec2(fdb, 23.7)) + tNorm * dirY)
            );
            vec2 dpUv = (udMotif - posUv) * vec2(cw, ch);
            float sz = (0.014 + 0.005 * hash12(vec2(fdb, 3.1))) * cw;
            if (abs(dpUv.x) < sz * 2.2 && abs(dpUv.y) < sz * 2.2) {
              float rotA = hash12(vec2(fdb, 5.2)) * 6.283 + u_time * (db == 0 ? 1.0 : -1.0);
              vec4 mRes = evalBespokeMotif(dpUv, sz, rotA, u_time + fdb * 1.7, fdb, 0.0);
              bgLit = mix(bgLit, mRes.rgb, mRes.a * 0.72);
            }
          }
        }

        vec2 us1 = planeUV(-0.058 * cw, oLoc, dLoc, cw, ch);
        vec3 sandStreams = vec3(0.0);
        if (matSand > 0.01) {
          vec2 us2 = planeUV(-0.036 * cw, oLoc, dLoc, cw, ch);
          vec2 grav = vec2(0.025 * sin(radians(u_yaw)), 0.020 * sin(radians(u_pitch)));
          float f1 = sin((us1.x + grav.x) * 18.0 + us1.y * 9.0 + u_time) * cos((us1.y + grav.y) * 14.0 - us1.x * 7.0 - u_time);
          float silk1 = pow(clamp(0.5 + 0.5 * f1, 0.0, 1.0), 3.2) * (0.4 + 0.6 * rHoloMask);
          float f2 = sin((us2.x - grav.x * 1.3) * 24.0 - us2.y * 13.0 - 2.0 * u_time) * cos((us2.y + grav.y * 1.2) * 19.0 + us2.x * 11.0 + u_time);
          float silk2 = pow(clamp(0.5 + 0.5 * f2, 0.0, 1.0), 3.6) * (0.35 + 0.65 * rHoloMask);
          sandStreams = (silk1 * u_sandCol1 * 0.24 + silk2 * u_sandCol2 * 0.22) * u_holoGain * matSand;
        }

        vec3 seq = vec3(0.0);
        if (matSeq > 0.01) {
          vec2 seqGrid = u_materialPreset == 1 ? vec2(18.0, 23.0) : vec2(15.0, 19.0);
          seq = evalQuicksandSequins(us1, seqGrid, lightDir, halfCam, u_time) * (0.85 * matSeq * u_holoGain);
        }
        bgWithSand = bgLit + sandStreams + seq;

        vec2 shBase = us1 + lightLoc.xy * 0.042 * vec2(1.0, cw / ch);
        float inSh = step(0.0, shBase.x) * step(shBase.x, 1.0) * step(0.0, shBase.y) * step(shBase.y, 1.0);
        float shBlur = texture(u_aux, clamp(shBase, 0.0, 1.0)).a * inSh;
        bgWithSand *= (1.0 - litShadowStr * shBlur);
      }

      cardCol = mix(bgWithSand, clamp(mLit, 0.0, 1.0), mA);
      if (u_tier != 0) {
        for (int i=0; i<12; ++i) {
          vec4 light = u_orbit[i];
          vec2 dp = (pxBase - light.xy) / cw;
          if (dot(dp, dp) > 0.011) continue;
          vec2 dir = vec2(cos(light.w), sin(light.w));
          float glow = 0.0;
          for (int j=0; j<5; ++j) {
            vec2 offset = dp + dir * (0.012 * float(j));
            float r2 = dot(offset,offset);
            glow += (exp(-r2/0.00003) + 0.20*exp(-r2/0.00036)) * exp(-0.7*float(j));
          }
          cardCol += glow * (1.0-mA*light.z) * (i%2==1 ? u_partCol1 : u_partCol2);
        }
      }
      vec4 obj = vec4(0.0);
      if (u_nearInfo.z > 0.0) {
        vec2 pivot = u_nearInfo.xy;
        vec2 delta = (planeUV(u_nearInfo.z * cw, oLoc, dLoc, cw, ch) - pivot) * vec2(cw, ch);
        delta.y += u_lift * sin(u_time) * ch;
        float theta = u_nearInfo.w * sin(2.0 * u_time);
        float c = cos(theta), s = sin(theta);
        vec2 uv = pivot + mat2(c, -s, s, c) * delta / vec2(cw, ch);
        if (all(greaterThanEqual(uv, vec2(0.0))) && all(lessThanEqual(uv, vec2(1.0)))) {
          obj = texture(u_nearTex, uv);
          if (u_tier == 0) cardCol = cardCol * (1.0 - obj.a) + obj.rgb;
          else {
            vec2 sh = uv + lightLoc.xy * vec2(0.042,0.032);
            float shadow = 0.0;
            for (int j=0; j<5; ++j) {
              float a = float(j)*1.256637;
              shadow += texture(u_nearTex, sh+vec2(cos(a),sin(a))*0.009).a;
            }
            cardCol *= 1.0-0.068*shadow;
          }
        }
      }
      cardCol = mix(cardCol, fgAccCol, fgAccA);
      if (u_breakoutOn == 1) {
        // Break-the-frame: masked parts of the subject go OVER the frame, with a soft contact shadow.
        vec2 ubo = clamp(ug + lightLoc.xy * 0.014, 0.0, 1.0);
        float boSh = texture(u_aux, ubo).a * texture(u_propMask, ubo).g;
        cardCol *= 1.0 - 0.34 * boSh * fgAccA * (1.0 - mA * boM);
        cardCol = mix(cardCol, clamp(mLit, 0.0, 1.0), mA * boM);
      }

      if (u_tier != 0) cardCol = cardCol * (1.0 - obj.a) + obj.rgb;
      // Post-composite Surface Lamination & Craft Coat (strictly face-protected via u_faceLock!)
      vec2 ugC = clamp(ug, 0.0, 1.0);
      vec2 fCenC = 0.5 * (u_faceLock.xy + u_faceLock.zw);
      vec2 fRadC = max(0.5 * (u_faceLock.zw - u_faceLock.xy), vec2(0.08));
      float faceProtect = smoothstep(0.66, 1.38, length((ugC - fCenC) / fRadC));
      float sweepU = 0.62 + 0.78 * sin(u_time);
      float bandD = (ug.x * 0.72 + ug.y * 0.52) - sweepU;
      float tiltShiftTop = 0.016 * u_yaw + 0.012 * u_pitch;
      float broadSweep = 0.28 + 0.72 * exp(-(bandD * bandD) / 0.14);

      if (u_materialPreset == 4) {
        // Matte Velvet + Spot-UV Hot Foil: deep soft-touch matte paper contrasting with blazing metal foil
        float vGrain = (hash12((gl_FragCoord.xy-u_offset) * 0.73) - 0.5) * 0.026;
        float spotMetal = max(texture(u_aux, ugC).g * mA, fgAccA * 0.85);
        vec3 matteCol = pow(max(cardCol, vec3(0.001)), vec3(1.13)) * 0.90 + vec3(vGrain);
        cardCol = mix(matteCol, cardCol, clamp(spotMetal * 1.15, 0.0, 1.0));
        float spotFoil = exp(-(bandD * bandD) / 0.025) * spotMetal * 0.42 * u_holoGain;
        cardCol += u_metalTint * spotFoil;
      } else {
        // Selected Holo Pattern top-foil sheen across dress, props, frame & bg (face stays 100% pure)
        float topHoloBase = u_materialPreset == 5 ? 0.46 : (u_materialPreset == 1 ? 0.12 : (u_materialPreset == 3 ? 0.16 : 0.28));
        vec3 topHoloRgb = evalHoloPattern(ugC, u_holoPattern, tiltShiftTop, halfCam, ch / cw);
        float topHoloAmt = topHoloBase * faceProtect * broadSweep * u_holoGain;
        cardCol += topHoloRgb * topHoloAmt * (1.0 - 0.52 * cardCol);

        if (u_materialPreset == 1) {
          // Acrylic Quicksand Brick: inner crystal prism rim + front-chamber floating holographic glitter
          float innerGlass = smoothstep(-15.0, -1.2, sd0) * (1.0 - smoothstep(-1.5, 0.5, sd0));
          vec3 prismRim = mix(vec3(0.92, 0.97, 1.0), spectral(ug.x * 2.0 + ug.y * 2.0 + tiltShiftTop * 2.5), 0.38);
          cardCol += prismRim * innerGlass * (0.28 + 0.35 * broadSweep);
          vec2 uFront = planeUV(0.015 * cw, oLoc, dLoc, cw, ch);
          vec3 frontGlitter = evalQuicksandSequins(uFront, vec2(11.0, 15.0), lightDir, halfCam, u_time + 1.4);
          cardCol += frontGlitter * (0.62 * faceProtect * u_holoGain);
        } else if (u_materialPreset == 2) {
          // Cracked Ice Lamination: crisp angular polygonal crystal facets snapping across the whole card
          vec3 iceTop = evalCrackedIce(ugC, halfCam, tiltShiftTop);
          float iceAmt = (0.48 + 0.22 * (1.0 - mA)) * faceProtect * u_holoGain;
          cardCol += iceTop * iceAmt * (1.0 - 0.48 * cardCol);
        } else if (u_materialPreset == 3) {
          // Etched / Guilloche SAR Foil: visible carved concentric metallic contour ridges
          float dTop = texture(u_depthNorm, ugC).r;
          float lumaTop = dot(cardCol, vec3(0.299, 0.587, 0.114));
          float ridgeWave = sin(dTop * 130.0 + (ugC.x * 20.0 - ugC.y * 16.0) + lumaTop * 14.0 + u_yaw * 0.14);
          float etchLine = pow(0.5 + 0.5 * ridgeWave, 5.0);
          vec3 foilCol = mix(u_metalTint, u_edgeSpec, 0.45);
          cardCol += foilCol * (etchLine * faceProtect * (0.22 + 0.44 * broadSweep) * u_holoGain);
        }
      }

      float glassBand = exp(-(bandD * bandD) / 0.0085) * 0.11 + exp(-(bandD * bandD) / 0.0009) * 0.13;
      if (u_materialPreset == 1) {
        float bandD2 = (ug.x * 0.72 + ug.y * 0.52) - (sweepU - 0.24);
        glassBand += exp(-(bandD2 * bandD2) / 0.0022) * 0.14;
      }
      vec2 spotC = vec2(0.5 + 0.28 * sin(u_time), 0.44 + 0.22 * cos(2.0 * u_time));
      vec2 spotD = (ug - spotC) * vec2(1.0, ch / cw);
      float spotlight = exp(-dot(spotD, spotD) / 0.16) * 0.08;
      float bevelRim = smoothstep(-4.5, -0.5, sd0) * (0.09 + 0.20 * max(0.0, sin(u_time) * (ug.x - 0.5) * 2.0 + 0.5));
      vec3 sheenCol = litSheenTint * ((glassBand + spotlight + bevelRim) * matGlass);
      cardCol = clamp(cardCol + sheenCol * (1.0 - 0.72 * cardCol), 0.0, 1.0);
    }

    float totalCardA = clamp(frontMask + edgeAlpha * (1.0 - frontMask), 0.0, 1.0);
    vec3 totalCardCol = mix(edgeCol, cardCol, frontMask);

    if (totalCardA > 0.005) {
      float sweepU = 0.62 + 0.78 * sin(u_time);
      for (int i = 0; i < 16; i++) {
        if ((u_tier != 0 && u_R[2].z < 0.12) || i >= u_glintCount) break;
        vec4 g = u_glints[i];
        float zg = g.w < 0.0 ? -0.082 * cw : (g.w > 0.5 ? 0.012 * cw : 0.016 * cw);
        float compG = (u_dCam - zg) / u_dCam;
        vec3 gLoc = vec3((g.x - 0.5) * cw * compG, (g.y - 0.5) * ch * compG, zg);
        vec3 gCam = u_R * gLoc;
        vec2 gPx = vec2(gCam.x, gCam.y + u_hoverY) * (u_dCam / (u_dCam - gCam.z));
        float arm = g.z * cw;
        vec2 d = pxBase - gPx;
        if (abs(d.x) < arm * 1.4 && abs(d.y) < arm * 1.4) {
          float distBand = abs((g.x * 0.72 + g.y * 0.52) - sweepU);
          float sweepTrig = exp(-(distBand * distBand) / 0.018);
          float twinkle = 0.25 + 0.75 * (0.5 + 0.5 * sin(2.0 * u_time + abs(g.w) * 6.283));
          float glintCap = u_propEnabled == 1 ? 0.92 : 1.35;
          float inten = min(glintCap, (u_propEnabled == 1 ? 0.20 : 0.28) * twinkle + (u_propEnabled == 1 ? 0.68 : 1.05) * sweepTrig) * u_holoGain;
          float curArm = arm * (0.65 + 0.55 * sweepTrig);
          float sig = max(1.1, curArm * 0.045);
          float ah = exp(-(d.y * d.y) / (2.0 * sig * sig)) * exp(-abs(d.x) / (curArm * 0.36));
          float av = exp(-(d.x * d.x) / (2.0 * sig * sig)) * exp(-abs(d.y) / (curArm * 0.36));
          float core = exp(-dot(d, d) / (2.0 * pow(curArm * 0.14, 2.0)));
          vec3 tint = g.w < 0.0 ? vec3(0.82, 0.95, 1.0) : vec3(1.0, 0.96, 0.86);
          totalCardCol += clamp((ah + av + core * 1.1) * inten, 0.0, glintCap) * tint * totalCardA;
        }
      }
      trCardA = totalCardA;
      trCardCol = clamp(totalCardCol, 0.0, 1.0);
      canvasCol = mix(canvasCol, trCardCol, totalCardA);

      // Single Hairline Prop Tip Ring & Delicate Cross Flare (cyc 0.43..0.65)
      if (!reverseSide && u_propEnabled == 1) {
        float fLife = (cyc - 0.43) / 0.22;
        if (fLife > 0.0 && fLife < 1.0) {
          float zf = 0.018 * cw;
          float compF = (u_dCam - zf) / u_dCam;
          vec3 fLoc = vec3((u_propTip.x - 0.5) * cw * compF, (u_propTip.y - 0.5) * ch * compF, zf);
          vec3 fCam = u_R * fLoc;
          vec2 fPx = vec2(fCam.x, fCam.y + u_hoverY) * (u_dCam / (u_dCam - fCam.z));
          vec2 df = pxBase - fPx;
          float distF = length(df);
          if (distF < 0.16 * cw) {
            float fadeIn = smoothstep(0.0, 0.10, fLife);
            float fadeOut = pow(1.0 - fLife, 1.75);
            float ringStr = fadeIn * fadeOut * u_propGain * u_holoGain;
            float curR = (0.014 + 0.105 * pow(fLife, 0.58)) * cw;
            float ringW = max(1.1, cw * 0.0018);
            float ang = atan(df.y, df.x);
            float arcMod = 0.70 + 0.30 * sin(ang * 2.0 + 0.65 + u_time);
            float ring = exp(-pow((distF - curR) / ringW, 2.0)) * arcMod * ringStr * 0.62;
            float flareEnv = fadeIn * pow(1.0 - fLife, 2.05) * u_propGain * u_holoGain;
            float cArm = (0.052 + 0.075 * (1.0 - fLife)) * cw;
            float cSig = max(0.85, cArm * 0.022);
            float needleH = exp(-(df.y * df.y) / (2.0 * cSig * cSig)) * exp(-abs(df.x) / (cArm * 0.44));
            float needleV = exp(-(df.x * df.x) / (2.0 * cSig * cSig)) * exp(-abs(df.y) / (cArm * 0.44));
            float pinhole = exp(-dot(df, df) / (2.0 * pow(max(1.2, cArm * 0.042), 2.0)));
            vec3 flareTint = mix(u_propTint, vec3(1.0, 0.99, 0.96), 0.55);
            vec3 propAdd = ring * u_propTint + clamp(needleH + needleV + pinhole * 0.65, 0.0, 0.92) * flareTint * flareEnv * 0.94;
            canvasCol += propAdd;
            trPropFlare = propAdd;
          }
        }
      }
    }
  }

  vec3 trMotifRgb = vec3(0.0);
  float trMotifA = 0.0;
  if (u_motifKind >= 0 && (u_tier == 0 || u_R[2].z > 0.15)) {
    for (int fp = 0; fp < 4; fp++) {
      float ffp = float(fp);
      float isBubble = (u_motifKind == 0 && fp >= 2) ? 1.0 : 0.0;
      float dirX = u_motifKind == 2 ? -1.0 : (u_motifKind == 1 ? 1.0 : 0.0);
      float dirY = (u_motifKind == 0 || u_motifKind == 3) ? -1.0 : 1.0;
      vec2 fpUv = vec2(
        0.08 + 0.84 * fract(hash12(vec2(ffp, 4.1)) + tNorm * dirX + ((u_motifKind == 0 || u_motifKind == 3) ? 0.035 * sin(u_time + ffp * 1.9) : 0.0)),
        0.08 + 0.84 * fract(hash12(vec2(ffp, 8.9)) + tNorm * dirY)
      );
      vec2 fCen = 0.5 * (u_faceLock.xy + u_faceLock.zw);
      vec2 fRad = max(0.5 * (u_faceLock.zw - u_faceLock.xy), vec2(0.08));
      float faceSafe = mix(0.14, 1.0, smoothstep(0.85, 1.55, length((fpUv - fCen) / fRad)));
      float zp = 0.022 * cw;
      float compP = (u_dCam - zp) / u_dCam;
      vec3 pLoc = vec3((fpUv.x - 0.5) * cw * compP, (fpUv.y - 0.5) * ch * compP, zp);
      vec3 pCam = u_R * pLoc;
      vec2 pPx = vec2(pCam.x, pCam.y + u_hoverY) * (u_dCam / (u_dCam - pCam.z));
      vec2 dp = pxBase - pPx;
      float pSize = (isBubble > 0.5 ? 0.011 : (0.016 + 0.005 * hash12(vec2(ffp, 2.3)))) * cw;
      if (abs(dp.x) < pSize * 2.0 && abs(dp.y) < pSize * 2.0) {
        float rotA = hash12(vec2(ffp, 7.1)) * 6.283 + u_time * (mod(ffp, 2.0) < 0.5 ? 1.0 : -1.0);
        vec4 mRes = evalBespokeMotif(dp, pSize, rotA, u_time + ffp * 2.1, ffp + 3.0, isBubble);
        float am = mRes.a * faceSafe * 0.90;
        canvasCol = mix(canvasCol, mRes.rgb, am);
        trMotifRgb = trMotifRgb * (1.0 - am) + mRes.rgb * am;
        trMotifA = clamp(trMotifA + am * (1.0 - trMotifA), 0.0, 1.0);
      }
    }
  }

  if (u_transparent == 1) {
    float inSafe = step(14.0, (gl_FragCoord.x-u_offset.x)) * step(gl_FragCoord.x-u_offset.x, u_res.x - 14.0)
                 * step(14.0, (gl_FragCoord.y-u_offset.y)) * step(gl_FragCoord.y-u_offset.y, u_res.y - 14.0);
    float auraR = length(auraDelta);
    float auraTr = aura * (1.0 - smoothstep(0.72, 1.12, auraR)) * inSafe;
    vec3 auraTrCol = u_auraCol * auraTr * 0.85;
    // Soften the contact shadow before it reaches the edge of the transparent surface.
    vec2 insetPx = 0.5 * u_res - abs(pxBase);
    float edgeFade = smoothstep(0.0, 0.11*u_res.x, min(insetPx.x, insetPx.y));
    float shTr = groundSh * 0.78 * edgeFade;
    float shOnly = clamp(shTr * (1.0 - trCardA), 0.0, 0.60);
    float bgTrA = clamp(auraTr * 0.65 + shTr * 0.78, 0.0, 0.88);
    vec3 compRgb = auraTrCol * (1.0 - shOnly) * (1.0 - trCardA) + trCardCol * trCardA;
    float compA = clamp(max(trCardA, max(bgTrA, shOnly)), 0.0, 1.0);
    float mAs = trMotifA * inSafe;
    compRgb = compRgb * (1.0 - mAs) + trMotifRgb * inSafe;
    compA = clamp(mAs + compA * (1.0 - mAs), 0.0, 1.0);
    vec3 pfS = trPropFlare * inSafe;
    float pfM = max(pfS.r, max(pfS.g, pfS.b));
    compA = clamp(max(compA, pfM), 0.0, 1.0);
    compRgb = min(compRgb + pfS, vec3(compA));
    if (compA < 0.002) {
      fragColor = vec4(0.0);
    } else {
      fragColor = vec4(compRgb,compA)*u_alpha;
    }
    return;
  }

  // 1-LSB dither eliminates 8-bit gradient banding on dark studio backdrops
  float dither = (hash12((gl_FragCoord.xy-u_offset)) - 0.5) * (1.2 / 255.0);
  fragColor = vec4(clamp(canvasCol + dither, 0.0, 1.0), 1.0);
}