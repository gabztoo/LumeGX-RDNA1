// What a tile of 64 pixels says as a whole, for a program that the console runs as one wave of 64 and we run as
// two waves of 32. Each wave puts down what its half says (tile_half), the group meets, and any thread then reads
// both halves together (tile_whole), as the console's one wave has them.

#ifndef TILE_PARTS
#define TILE_PARTS 2 // (a test on a device with narrower waves has more)
#endif
groupshared uint tile_halves[TILE_PARTS][8];

struct TileWhole
{
    bool one_level;  // every pixel has the same light, rounded to 8 bits
    bool one_age;    // ... light gathered over as many pictures
    uint least_age;
    float sum;       // of the light
    float squares;   // ... and of its square
    float nearest;   // the least of the pixels' own widths
};

// half_: 0 or 1, the same in the whole wave.
void tile_half(uint half_, uint level, uint age, float light, float square, float width)
{
    const uint level0 = WaveReadLaneFirst(level), age0 = WaveReadLaneFirst(age);
    const bool levels = WaveActiveAllTrue(level == level0), ages = WaveActiveAllTrue(age == age0);
    const uint least = WaveActiveMin(age);
    const float sum = WaveActiveSum(light), squares = WaveActiveSum(square), nearest = WaveActiveMin(width);
    if (WaveIsFirstLane())
    {
        tile_halves[half_][0] = level0;
        tile_halves[half_][1] = levels ? 1u : 0u;
        tile_halves[half_][2] = age0;
        tile_halves[half_][3] = ages ? 1u : 0u;
        tile_halves[half_][4] = least;
        tile_halves[half_][5] = asuint(sum);
        tile_halves[half_][6] = asuint(squares);
        tile_halves[half_][7] = asuint(nearest);
    }
}

// Behind a barrier for the whole group.
TileWhole tile_whole()
{
    TileWhole t;
    t.one_level = tile_halves[0][1] != 0u;
    t.one_age = tile_halves[0][3] != 0u;
    t.least_age = tile_halves[0][4];
    t.sum = asfloat(tile_halves[0][5]);
    t.squares = asfloat(tile_halves[0][6]);
    t.nearest = asfloat(tile_halves[0][7]);
    [unroll] for (uint k = 1u; k < TILE_PARTS; k++)
    {
        t.one_level = t.one_level && tile_halves[k][1] != 0u && tile_halves[k][0] == tile_halves[0][0];
        t.one_age = t.one_age && tile_halves[k][3] != 0u && tile_halves[k][2] == tile_halves[0][2];
        t.least_age = min(t.least_age, tile_halves[k][4]);
        t.sum += asfloat(tile_halves[k][5]);
        t.squares += asfloat(tile_halves[k][6]);
        t.nearest = min(t.nearest, asfloat(tile_halves[k][7]));
    }
    return t;
}
