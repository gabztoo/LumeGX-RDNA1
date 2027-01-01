//! The fog's march of the lamps' light (`CS_GatherRaymarchedLocalLightsClassified`), which only adds the glow of lamps to the
//! haze: left out with the switch, as our D3D12 path leaves it out by itself.

use std::sync::OnceLock;

pub const NO_FOG_LAMPS: &str = "LGX_NO_FOG_LAMPS";

/// Whether they are left out in this run.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on(NO_FOG_LAMPS);
        if on {
            tracing::info!("lgx pso: the light of lamps in the fog is left out ({NO_FOG_LAMPS})");
        }
        on
    })
}

/// Whether the program of the index's name `name` is one of them.
pub(super) fn is_one(name: u128) -> bool {
    PROGRAMS.binary_search(&name).is_ok()
}

/// The reason given for a dispatch of theirs.
pub const LEFT_OUT: &str = "the light of lamps in the fog, left out by its switch";

/// Whether program `cs` is left out as one of them.
pub fn left_out(cs: &super::key::Hash) -> bool {
    on() && super::admit::name(cs).is_some_and(is_one)
}

/// Sorted.
const PROGRAMS: [u128; 32] = [
    0x069361a5dbf6c1e560fd6d5c1d5fd8bb,
    0x194a5c4c21f8bd75b2f8d0d17cfe9587,
    0x1c6c079949ae1110f50627a68a66b16a,
    0x20e2d7bb3d997110a92d5ccfe1ea0c64,
    0x28963a109a2e0200454a1e3061d70451,
    0x2eed58d3684821c84d39d29dc7294dd4,
    0x3475ff8cdf4b3e3747977404a5030dfb,
    0x38bc22f1d7533da7f6f47d08e6046089,
    0x3a1a56bf0d3e7b06259740d89a3d6f6c,
    0x464bc41bdbeea65c3550e38fd6a446f8,
    0x5f8aa05a327757767e1b5fd222b21988,
    0x601b55c19733d5f0649b19c808b5586e,
    0x6ebaf5cd6ee764d41a8cfda8e03a20d8,
    0x6f3044afc5505bca53d8462bd9bfb690,
    0x8330778cba7ba7931db6ac8115e22ffd,
    0x8331e0addcd64568c5737b0f5a957b2c,
    0x87babaa96adde2e851693eab90d69346,
    0x8992048c4579dabdfbac6587bf6ecf45,
    0x8c4f3eb2d1c0afc3c1a7c385f3aa75c2,
    0xa20a19423d8f974499c709a44db20753,
    0xb181ae5f818f4fc47878f7f529df1be0,
    0xb4ddf2c8952d001672d9e7549b51a0b8,
    0xc3dbf294dced2e34557964b4bb7122a4,
    0xc4264c1d78de4acb0cc45ccbc7114571,
    0xda662c36447d015f9b98e9f68626008a,
    0xdd36edd9d9d152086dfc1715bff078d8,
    0xe183f9e05a04e1fde696078948cea321,
    0xe6c2d72db8285c4621ee9e3fde0b16cc,
    0xebdc13742782f7c5df7122f86fb021a8,
    0xec0019afa6c30597b59f3cb3d6df5dd5,
    0xfe5bb3de16e4aff2fe56034d3c8c14be,
    0xffca3ff96df871d12733c285f19c4844,
];

#[cfg(test)]
mod tests {
    #[test]
    fn the_lamps_programs_are_found() {
        assert!(super::PROGRAMS.is_sorted() && super::PROGRAMS.iter().all(|&n| super::is_one(n)));
        // CS_Gather_Classified_19, the march of the fog itself.
        assert!(!super::is_one(0xdce3d6e6fc36ed202c19fa92d4f30784));
    }
}
