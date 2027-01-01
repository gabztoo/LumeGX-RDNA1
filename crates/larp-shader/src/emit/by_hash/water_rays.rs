// The entry of `by_hash::WATER_RAYS`; read by `lower::Lower::ray_sent`. Byte offsets of the title's instructions.
//
// CS_TemporalResolve2_Water makes the water's reflection out of the rays' picture, which has a colour and a word a texel: the ray's
// direction and state. A place no ray was sent for has a word of all ones (the program before the rays writes it off the water, the
// one that fills gaps where it finds no neighbour), and nobody writes its colour: it holds what its memory held before. The program
// asks for the word (bit 29) ahead of its first takes. Then it goes through the nine texels around, and where one is black through
// those next to it, and takes any colour but black: there it does not ask, and along a shore old memory shows.
//
// Only a word of all ones is no ray. A texel left out to save rays has bit 29 set as well, and its neighbour's colour.
//
// Found by TibixDev (iceboerg00/larp-amd #720; larp cdbb6e623).
WaterRays {
    hash: 0x9a33_a94e_2820_9a2f,
    asks: 0x5cc,
    loads: &[0x12244, 0x12294, 0x122d0, 0x12314, 0x1236c, 0x1246c, 0x124bc, 0x124f8, 0x1253c, 0x12594],
}
