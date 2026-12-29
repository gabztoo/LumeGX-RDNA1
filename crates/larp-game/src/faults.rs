//! Places in the title's code where a fault says more than its address
//! (`larp_loader::title_faults`), by build.

use larp_loader::{BadRead, Call, Interpreter, NoFile, Places, Step};

const FAULTS: &[(&str, Places)] = &[(
    "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
    Places {
        // sub_143DE2550(thread). One way in, sub_143DE1F10: the title calls
        // a script function, each frame's update, a finished request's and
        // a waiting script's next step alike.
        interpreter: Interpreter {
            start: 0x3DE_2550,
            end: 0x3DE_9BAB,
            thread_at: 0x58,
            frame: 0x48,
            top: 0x90,
            // Steps 135, 136, 137 and 399: mov rdi, [r15]. On at the table of
            // steps put back in r12, then the next step.
            call: Call { at: 0x3DE_5CEA, on: 0x3DE_5E47, code: &[0x4C, 0x8D, 0x25, 0xB2, 0xDA, 0x76, 0x02, 0xE9, 0xD2, 0x37, 0x00, 0x00] },
        },
        steps: &[
            // sub_140810F10, a task that follows a synchronised scene: it
            // asks the scene (+0x780) for its phase, moves the ped, which
            // can end and clear the scene, and asks again. On at its "the
            // scene is over".
            Step { at: 0x81_104F, to: 0x81_1082, reads: None, what: "a synchronised scene that ended while its task ran; the task ends" },
            // sub_140FA8A60(record), a new draw record for a thing of the world: it asks for the
            // thing's own record of its model and reads that untested, where sub_140FA8B70, which it
            // called just before, tests the same answer. On at its way for a thing with no more to
            // set (mov rcx, rdi: the thing, still in its register).
            Step { at: 0xFA_8ABA, to: 0xFA_8B4D, reads: Some(0x2B), what: "a thing of the world that was being taken away as its draw record was made" },
        ],
        files: &[
            // sub_142236E00: no archive of the game's own list was found
            // (it looks for packcache:/appdata0.rpf, the first it opens).
            NoFile { at: 0x223_7178, file: "appdata0.rpf", what: "it holds the list of the others" },
            // sub_141CE6DF0: of the entries of packcache:/install.dat meant for this
            // console fewer were mounted than were due (sub_14292D370).
            NoFile { at: 0x1CE_6E13, file: "*.rpf", what: "one of those the game opens at its start" },
            // sub_145815270: the vehicles' list (transportinfo) was found
            // in an archive but could not be loaded.
            NoFile { at: 0x581_528D, file: "*.rpf", what: "the one with the list of vehicles, which could not be loaded" },
        ],
        // stream_ds_enqueue_page: a read asked of a file ends inside one of
        // its compressed blocks, so its table of blocks and what the title
        // knows of the texture in it do not agree.
        reads: &[BadRead { at: 0x4FF_D879 }],
    },
)];

/// The places of the build with this hash.
pub fn faults(blake3_hex: &str) -> Option<Places> {
    FAULTS.iter().find(|(hash, _)| *hash == blake3_hex).map(|(_, places)| *places)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only of the build these places are of: the same offsets are other code in another.
    #[test]
    fn the_stops_for_want_of_a_file_are_known_by_the_build() {
        let files = faults("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93").unwrap().files;
        let of = |at: usize| files.iter().find(|f| f.at == at).map(|f| f.file);
        assert_eq!([of(0x223_7178), of(0x1CE_6E13), of(0x1CE_6E14)], [Some("appdata0.rpf"), Some("*.rpf"), None]);
        assert!(faults("b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e94").is_none());
    }
}
