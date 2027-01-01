# The native recorder (`LARP_NATIVE=1`)

The game's draw and dispatch functions are taken over. The recorder reads the game's own draw state and records the
host's commands from it, so the game's console list calls, and our work inside each of them, are left out. That costs the
processor less for each draw. Where the graphics card is the limit it gives no more frames.

On by itself with the Vulkan backend on RX 5000 cards (`LGX_BY_CARD`). With DirectX 12 it is off by default and for
development.

| Part | Where | Switch |
|---|---|---|
| Reads the game's state, fills tables | `crates/larp-native` | `LARP_NATIVE` |
| Records for the Vulkan backend | `crates/lgx-gpu/src/rec/native.rs` | with `LUMEGX_RENDER=lgx` |
| DirectX 12: straight to the host's list | `crates/larp-gpu/src/draw/native.rs` | `LARP_NATIVE_BIND` |
| DirectX 12: views hold their buffers, lists do not note them again | `crates/larp-gpu/src/descriptor/stage.rs` | `LARP_NATIVE_SETTLED` |
| DirectX 12: buffers lie on the card at the game's own addresses | `crates/larp-gpu/src/cardspace.rs` | `LARP_NATIVE_SPACE` |
| DirectX 12: the lighting's driver calls on a thread of their own | `crates/larp-gpu/src/carry.rs` | `LARP_NATIVE_CARRY` |

Draws whose pipeline is not made yet, and the few others it cannot take, go the general way.
