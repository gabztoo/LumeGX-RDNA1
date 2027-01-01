//! The programs of the title's own builder of ray-tracing structures, by the shader index's names: they rely on two things
//! of the console that no instruction of theirs says.
//!
//! Four are dispatched by a number of threads ([`by_threads`]): the console starts just as many, here the last group starts
//! whole. Box16 and Box32 count the lanes that are on to find their children, the two others write by the thread's number.
//! And a box is made from boxes that other groups of the same dispatch wrote, by the last thread to come up from them: it
//! must see them.

const BY_THREADS: [u128; 4] = [
    0x574a1e96340f9864d4a7e6b7a2708978, // Box32Rehydration
    0x707d7fa653c23deb8a0797156efd0703, // Box16Rehydration
    0xaa2cbe9c8fb60a04aed635af8c59a077, // DecompressHeader
    0x1e569a78ad89cf13bb8e3a4ebbc14f1e, // ReloadTriangles
];

/// In order.
#[rustfmt::skip]
const PROGRAMS: [u128; 52] = [
    0x04e85a1a614e8b219a58c6fc54c62c02, // InitPartitionedHeaders
    0x06a5c5b9db7544ca9e77b53b72e4e056, // RearrangeTriangles
    0x06cb28562b1c85061230c6995ce8c663, // PrefixSum4096
    0x0dcd37ffe7a48c13a36a42960660fe27, // PrefixSum256
    0x0e9b5423b5eec31686325bd2f876f1f0, // BitonicInnerSortCS
    0x1107a08851198c36381272dbe9b36e9f, // BitonicOuterSort64CS
    0x165f1029dbead52f95f59322b0c01ce5, // GetBVHCompactedSize
    0x1852bc10e9fd9c8c1c9ecae0a245992c, // ReloadProcedurals
    0x1898e960d5025cb3f5a78573ada3ebc7, // CopyCounters
    0x1e569a78ad89cf13bb8e3a4ebbc14f1e, // ReloadTriangles
    0x2253e3517b104cdc263a21596088af67, // RefitBVH4
    0x2284d417f181fa266267b1ccacc02c05, // BuildApexPointMap
    0x2398d81b6baa9a30b1a1c1b1d2103f64, // PT_WriteInstances
    0x2948e5d6f75a789e9d8feceb233b3548, // LeafRehydration
    0x2961ea75e83b8dae1efb6cf1cc45efc2, // BuildKDOP
    0x2c0a56987c4fb86d999f49b2da05db5b, // PrefixSum64
    0x2eba954cd060f385d5675f2e558c3ff6, // BitonicInnerSort64CS
    0x3defd1b130ee574f51e85f09c30b7241, // BuildBVHSplits64
    0x41309e558a39e0a2d1b819ab9e566628, // FindTreelets
    0x41e2c597d978050240ba5d5a6f6b5750, // PT_WriteOfflinePartition
    0x41faf2737aa27cec48994e16f201add6, // ResetKDOP
    0x4570445fc0dea5c2a8a84877e87da5a0, // LoadTriangles
    0x45fc4207c316b0da23fb706fa0b9fcac, // RadixAlloc
    0x48cd71ac827c5c524f49e047c6fb343c, // PT_BeginPass
    0x574a1e96340f9864d4a7e6b7a2708978, // Box32Rehydration
    0x5c9fb375d46581fcf33052c7d0fc065a, // PT_WritePartitions
    0x67512b1706c912196880de26672f25ea, // RearrangeBVHs
    0x707d7fa653c23deb8a0797156efd0703, // Box16Rehydration
    0x70a6f36d7246ea36ab0e1d28ca4524a4, // LoadInstances
    0x7507c09e95275cdc4ef7e3478ce485a2, // ResetToIndexBuffer
    0x871df6bcb83fedf1a74461b99d5b7f94, // BitonicPreSort64CS
    0x889f25e3caca319cfa6252d3f1eedb57, // BitonicOuterSortCS
    0x88a45cc84fa72bf10d4dc95b9629f68b, // CopyForBVHUpdate
    0x8f31b577814d63ce6eec132de49f6734, // LoadProceduralGeometry
    0x8f73f1f16d62352b1923d664fd7f8efa, // CalculateMortonCodes
    0x9f2035af2e9a489e05e967182b42088c, // PrefixSum512
    0xa6a068d5a37174d0927e29199679dfc3, // ResetCounterValues
    0xa89e7a2556f44df327597fd00a17b60b, // BitonicPreSortCS
    0xaa2cbe9c8fb60a04aed635af8c59a077, // DecompressHeader
    0xacbdbfc02d5dd0fc9029fabc022464d3, // ConstructBVH4
    0xbaa0c36d4ec1945e18cfd4ea64ad5b79, // PT_LoadInstances
    0xc27de34af77637b6cfe331232dd7c011, // CalculateMortonCodes64
    0xd45483d928d24f251a199a3914942a2b, // PrefixSum128
    0xda5a6092e18902ed76e46a325b5bac58, // RadixReset
    0xda746eca48c32408d4e8d7104f2f5b44, // SplitInstances
    0xe7b47c0b6e602e651fa8da48ae366701, // PT_ConstructBVH4
    0xead68380f86ee9d4a697891122371870, // InitHeaders
    0xef450e99d46ebd7798b94f0dc526d112, // PrefixSum1024
    0xf82f418123b74187411a856f702f285d, // RadixCount
    0xfab3fd94e31e8e8180e60ecf87a00510, // PrefixSum2048
    0xfadbfdc310b3a7440b15f64263d2fdf7, // CopyAndCompactBVH
    0xfdff7b0eba03f75e4d6b7bd092ccfacf, // BuildBVHSplits
];

pub fn is_one(name: u128) -> bool {
    PROGRAMS.binary_search(&name).is_ok()
}

/// Whether its lanes past the number of threads asked for are off: the push words from [`THREADS_WORD`] on hold it.
pub fn by_threads(name: u128) -> bool {
    BY_THREADS.contains(&name)
}

/// Push word of the number of threads in x; y and z follow.
pub const THREADS_WORD: usize = 35;
/// What they hold in a dispatch by groups: every lane is on.
pub const ALL: [u32; 3] = [u32::MAX; 3];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_can_be_searched() {
        assert!(PROGRAMS.is_sorted() && BY_THREADS.iter().all(|n| is_one(*n)) && !is_one(1));
        assert!(THREADS_WORD >= usize::from(crate::pso::table::COMPUTE_WORDS) && THREADS_WORD + 3 <= crate::pso::spirv::WORDS);
    }
}
