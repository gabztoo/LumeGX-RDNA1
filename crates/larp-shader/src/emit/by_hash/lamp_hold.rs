// The entry of `by_hash::LAMP_HOLD_CODE`: as those of `CODE`, but only with `parts::Part::LampHold`.
//
// CS_ScreenProbes_RadianceSpatialFilter blends each direction of a light probe with what it was, up to 16 frames of it. What it
// was is first held against the nine directions around it as they are in this frame, mean and spread: farther off than one and a
// half spreads, and it is moved to them, all the way (the excess times infinity, clamped to 1). A small lamp is one or two
// directions wide: in a frame whose rays miss it, all nine are dark and even, and its light of 16 frames is gone at once. So the
// light beside such lamps comes and goes. Here it is moved by the excess itself, at most 1 / (2 pi) of the way in a frame: a lamp
// missed for a frame stays, and one that was put out is at a tenth after some nine frames.
&[Code {
    len: 7808,
    fnv: 0x4322524e7f96607c,
    from: 0x1880,
    to: 0x188c,
    // v_med3_f32 v9, v9, 0, 0.15915494 for v_mul_legacy_f32 v9, lit(0x7f800000), v9 clamp
    words: &[0xD557_0009, 0x03E1_0109],
    every_host: true,
}]
