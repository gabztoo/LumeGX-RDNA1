//! Which location each value has on its way from the first stage to the pixel program.
//!
//! The pixel program's signature decides: a row of it that the program reads is one location, the rows in their order and
//! without gaps, and a column is that component. Both stages are translated with the same [`Link`]:
//!
//! * the first stage writes component `from` of its outputs ([`Output`]) to the place `to` of each of [`Link::fed`], and nothing
//!   else but what the rasterizer takes (position, clip and cull distances);
//! * the pixel program reads its input component at [`Link::input`]; one that no output feeds is 0.
//!
//! The two find each other by semantic name and index, and by the column within the element. What holds for every place, in both
//! stages:
//!
//! * each component is a variable of its own, a 32-bit float (`Location`, `Component`), whatever the signature calls it: an
//!   integer goes as its bits, a 16-bit value as the 32-bit float it stands for;
//! * how it is interpolated only the pixel program says. A value of a primitive is written alike for its three vertices.
//!
//! A pixel program that is not translated finds its values otherwise, and only the first stage is ours then:
//!
//! * one that was written by hand declares vectors: with [`Link::joined`] a location is one vector of four;
//! * the console's own code reads its attributes by their numbers, 16-bit values two to a component as the console exports
//!   them: [`Link::to_code`]. Those locations are joined, too.
//!
//! What is joined and read, but fed by nothing, is written as 0.
//!
//! A program that draws the records of a mesh program takes its work from [`Link::fed`]: `from` names the plane to load.
//! Without a pixel program the link is empty ([`Link::default`]).

use crate::ShaderError;
use crate::dxbc::{Container, FourCC};
use crate::emit::container::SigElement;
use crate::emit::{lower, signature};
use crate::native::{HwStage, StageIo, Usage, native_programs};

/// A component of the first stage's outputs: `row * 4 + column` in its signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Output {
    /// A vertex's (`OSG1`).
    Vertex(u8),
    /// A primitive's, of a mesh program (`PSG1`).
    Primitive(u8),
}

/// A place between the stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Place {
    pub location: u8,
    pub component: u8,
    /// The value is a 16-bit float in the low half of the component, or (`true`) in its high half.
    pub half: Option<bool>,
}

/// An attribute of a pixel program in the console's own code: what the card has to be told of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attribute {
    /// None: the program does not read it, or nothing feeds it.
    pub location: Option<u32>,
    pub flat: bool,
    /// 16-bit values in the low halves, and in the high ones too.
    pub half: bool,
    pub second_half: bool,
}

/// An input component of the pixel program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Tie {
    /// `row * 4 + column` in its signature.
    input: u8,
    /// What feeds it, and by way of which place.
    fed: Option<(Output, Place)>,
}

/// See the top of this file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Link {
    /// By input; for the console's code by place.
    ties: Vec<Tie>,
    joined: bool,
}

impl Link {
    /// The link of a vertex or mesh program and a pixel program, by their containers.
    pub fn between(first: &[u8], pixel: &[u8]) -> Result<Link, ShaderError> {
        let (first, pixel) = (Container::parse(first)?, Container::parse(pixel)?);
        let inputs = part(&pixel, FourCC::ISG1)?;
        Ok(Self::of(&part(&first, FourCC::OSG1)?, &part(&first, FourCC::PSG1)?, &inputs))
    }

    /// The link of a program with one that takes, or gives, just what it gives or takes: for looking at it alone.
    pub fn alone(container: &[u8], pixel: bool) -> Result<Link, ShaderError> {
        let all = part(&Container::parse(container)?, if pixel { FourCC::ISG1 } else { FourCC::OSG1 })?;
        Ok(Self::of(&all, &[], &all))
    }

    /// From the outputs of a vertex and of a primitive, and the pixel program's inputs.
    pub(crate) fn of(vertex: &[SigElement], primitive: &[SigElement], inputs: &[SigElement]) -> Link {
        let mut ties = Vec::new();
        for e in inputs.iter().filter(|e| e.kind == 0) {
            for column in 0..e.cols {
                let Some(input) = component(e, column) else { continue };
                ties.push((input, feeding(vertex, primitive, e, column)));
            }
        }
        ties.sort_unstable_by_key(|t| t.0);
        ties.dedup_by_key(|t| t.0);
        let mut rows: Vec<u8> = ties.iter().filter(|t| t.1.is_some()).map(|t| t.0 / 4).collect();
        rows.dedup();
        let place = |input: u8| Place { location: rows.iter().position(|&r| r == input / 4).expect("a row fed") as u8, component: input % 4, half: None };
        Link { ties: ties.into_iter().map(|(input, from)| Tie { input, fed: from.map(|f| (f, place(input))) }).collect(), joined: false }
    }

    /// The same places, each location one vector of four.
    pub fn joined(self) -> Link {
        Link { joined: true, ..self }
    }

    pub(crate) fn is_joined(&self) -> bool {
        self.joined
    }

    /// The link of a vertex or mesh program and a pixel program that runs in the console's own code, and that one's attributes by
    /// their numbers. `read`: those the code reads, a bit each.
    pub fn to_code(first: &[u8], pixel: &[u8], read: u64) -> Result<(Link, Vec<Attribute>), ShaderError> {
        let (first, pixel) = (Container::parse(first)?, Container::parse(pixel)?);
        let programs = native_programs(pixel.part(FourCC::DXIL).ok_or(ShaderError::Malformed("no DXIL part"))?.data)?;
        let io = programs.iter().find(|p| p.stage == HwStage::Ps).map(|p| &p.io).ok_or(ShaderError::Malformed("no pixel program"))?;
        Self::of_attributes(&part(&first, FourCC::OSG1)?, &part(&first, FourCC::PSG1)?, &part(&pixel, FourCC::ISG1)?, io, read)
    }

    pub(crate) fn of_attributes(vertex: &[SigElement], primitive: &[SigElement], inputs: &[SigElement], io: &StageIo, read: u64) -> Result<(Link, Vec<Attribute>), ShaderError> {
        let StageIo::Ps { inputs: entries, .. } = io else { return Err(ShaderError::Malformed("no pixel program")) };
        let count = entries.iter().map(|i| u32::from(i.attr) + 1).max().unwrap_or(0);
        if count > 32 || read >> count != 0 {
            return Err(ShaderError::Malformed("an attribute that nothing is said of"));
        }
        let fed = |row: u8, col: u8| {
            let e = inputs.iter().find(|e| e.kind == 0 && e.row == Some(row.into()) && (e.col..e.col + e.cols).contains(&col))?;
            Some((row * 4 + col, feeding(vertex, primitive, e, col - e.col)?))
        };
        let (mut ties, mut attributes, mut location) = (Vec::new(), Vec::new(), 0);
        for number in 0..count {
            let entry = entries.iter().find(|i| u32::from(i.attr) == number).filter(|_| read >> number & 1 != 0);
            let Some(i) = entry else {
                if read >> number & 1 != 0 {
                    return Err(ShaderError::Malformed("an attribute that nothing is said of"));
                }
                attributes.push(Attribute { location: None, flat: true, half: false, second_half: false });
                continue;
            };
            if i.usage != Usage::Generic {
                return Err(ShaderError::Malformed("an attribute that is no value of the title's"));
            }
            let mut here = Vec::new();
            for component in 0..4 {
                let halves = if i.fp16 { [Some(false), Some(true)].as_slice() } else { &[None] };
                for &half in halves {
                    let of = match half {
                        None => Some((i.row, component)),
                        Some(high) => lower::input_half(io, inputs, i, 2 * component + u8::from(high)),
                    };
                    if let Some((input, from)) = of.and_then(|(row, col)| fed(row, col)) {
                        here.push(Tie { input, fed: Some((from, Place { location, component, half })) });
                    }
                }
            }
            let of_primitive = here.iter().filter(|t| matches!(t.fed, Some((Output::Primitive(_), _)))).count();
            if of_primitive != 0 && of_primitive != here.len() {
                return Err(ShaderError::Malformed("an attribute of a vertex and of its primitive"));
            }
            attributes.push(Attribute { location: (!here.is_empty()).then_some(location.into()), flat: i.flat || of_primitive != 0, half: i.fp16, second_half: i.pack2 });
            location += u8::from(!here.is_empty());
            ties.extend(here);
        }
        Ok((Link { ties, joined: true }, attributes))
    }

    /// Every value that goes over, with its place, in the order of the places.
    pub fn fed(&self) -> impl Iterator<Item = (Output, Place)> + '_ {
        self.ties.iter().filter_map(|t| t.fed)
    }

    /// Where an output component goes: to no place where the pixel program has no input for it.
    pub fn output(&self, from: Output) -> Option<Place> {
        self.fed().find(|f| f.0 == from).map(|f| f.1)
    }

    /// Where the pixel program finds component `input` (`row * 4 + column` of its signature): `Some(None)` where nothing feeds
    /// it, `None` if it is no input at all.
    pub fn input(&self, input: u8) -> Option<Option<Place>> {
        self.ties.iter().find(|t| t.input == input).map(|t| t.fed.map(|f| f.1))
    }

    /// The locations taken: 0 up to this.
    pub fn locations(&self) -> u32 {
        self.fed().last().map_or(0, |(_, p)| u32::from(p.location) + 1)
    }
}

/// What feeds `column` of the pixel program's element `e`, of the outputs of a vertex and of a primitive.
fn feeding(vertex: &[SigElement], primitive: &[SigElement], e: &SigElement, column: u8) -> Option<Output> {
    let same = |h: &&SigElement| h.row.is_some() && h.kind == 0 && e.kind == 0 && e.index == h.index && e.name.eq_ignore_ascii_case(&h.name);
    // The output at `column` of the element like `e`.
    let find = |all: &[SigElement]| all.iter().find(same).filter(|h| column < h.cols).and_then(|h| component(h, column));
    find(vertex).map(Output::Vertex).or_else(|| find(primitive).map(Output::Primitive))
}

/// `row * 4 + column` of column `column` of `e`.
fn component(e: &SigElement, column: u8) -> Option<u8> {
    u8::try_from(e.row? * 4 + u32::from(e.col + column)).ok()
}

fn part(c: &Container, name: FourCC) -> Result<Vec<SigElement>, ShaderError> {
    c.part(name).map_or(Ok(Vec::new()), |p| signature(p.data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(name: &str, index: u32, row: u32, col: u8, cols: u8) -> SigElement {
        let kind = if name == "SV_Position" { 3 } else { 0 };
        SigElement { name: name.into(), index, kind, comp: 9, interp: 0, row: Some(row), col, cols, usage: 0, half: false }
    }

    fn at(location: u8, component: u8) -> Place {
        Place { location, component, half: None }
    }

    #[test]
    fn values_find_each_other_by_name_and_take_no_more_locations_than_are_read() {
        // (The pixel program lacks TEXCOORD1, and has the others in other rows and columns.)
        let first = [el("SV_Position", 0, 0, 0, 4), el("TEXCOORD", 0, 1, 0, 4), el("TEXCOORD", 1, 2, 0, 2), el("COLOR", 0, 3, 1, 3)];
        let pixel = [el("SV_Position", 0, 0, 0, 4), el("color", 0, 2, 0, 3), el("TEXCOORD", 0, 5, 0, 2)];
        let link = Link::of(&first, &[], &pixel);
        assert_eq!(link.locations(), 2);
        let all: Vec<_> = link.fed().collect();
        assert_eq!(all, [
            (Output::Vertex(13), at(0, 0)),
            (Output::Vertex(14), at(0, 1)),
            (Output::Vertex(15), at(0, 2)),
            (Output::Vertex(4), at(1, 0)),
            (Output::Vertex(5), at(1, 1)),
        ]);
        // What one stage writes to a place the other reads there.
        for (from, place) in all {
            assert_eq!(link.output(from), Some(place));
        }
        assert_eq!((link.input(8), link.input(21)), (Some(Some(at(0, 0))), Some(Some(at(1, 1)))));
        // Not read; read by nobody; the position is no value of the link's.
        assert_eq!((link.output(Output::Vertex(6)), link.output(Output::Vertex(8)), link.output(Output::Vertex(0)), link.input(0)), (None, None, None, None));
    }

    #[test]
    fn what_nothing_feeds_takes_no_location_and_primitives_have_their_own_rows() {
        let vertex = [el("A", 0, 1, 0, 2)];
        let primitive = [el("B", 0, 1, 0, 1)];
        let pixel = [el("GONE", 0, 0, 0, 4), el("A", 0, 1, 0, 4), el("B", 0, 2, 0, 1)];
        let link = Link::of(&vertex, &primitive, &pixel);
        assert_eq!(link.fed().collect::<Vec<_>>(), [(Output::Vertex(4), at(0, 0)), (Output::Vertex(5), at(0, 1)), (Output::Primitive(4), at(1, 0))]);
        // An element that is not there, and the columns past the end of one that is.
        assert_eq!((link.input(0), link.input(6), link.input(9)), (Some(None), Some(None), None));
        assert_eq!(Link::default().locations(), 0);
    }

    /// The title's pipelines (`LGX_BATCH_FROM`: the folder with the D3D12 layer's list of them and the programs) whose pixel program
    /// has 16-bit attributes: what an attribute's halves are by its own description is what the other program exports in that dword.
    #[test]
    fn halves_lie_where_the_other_stage_exports_them() {
        let Some(from) = std::env::var_os("LGX_BATCH_FROM").map(std::path::PathBuf::from) else { return eprintln!("LGX_BATCH_FROM names no folder: skipped") };
        let [shaders, pipelines] = ["created-shaders.bin", "created-pipelines.bin"].map(|f| std::fs::read(from.join(f)).unwrap());
        fn records(file: &[u8]) -> Vec<&[u8]> {
            let (mut rest, mut all) = (&file[8..], Vec::new());
            while let Some((one, more)) = rest.split_first_chunk::<4>().and_then(|(len, more)| more.split_at_checked(u32::from_le_bytes(*len) as usize)) {
                all.push(one);
                rest = more;
            }
            all
        }
        let mut programs = std::collections::HashMap::new();
        for bytes in records(&shaders) {
            let Ok(c) = Container::parse(bytes) else { continue };
            let Some(Ok(all)) = c.part(FourCC::DXIL).map(|p| native_programs(p.data)) else { continue };
            let Some(p) = all.into_iter().find(|p| matches!(p.stage, HwStage::Vs | HwStage::Ms | HwStage::Ps)) else { continue };
            let signature = part(&c, if p.stage == HwStage::Ps { FourCC::ISG1 } else { FourCC::OSG1 }).unwrap();
            programs.insert(blake3::hash(bytes).as_bytes()[..8].to_vec(), (signature, p.io));
        }
        // (Of a pipeline: how many programs, then the stage and the name of each, the name's bytes from the last.)
        let sets: std::collections::BTreeSet<(Vec<u8>, Vec<u8>)> = records(&pipelines)
            .into_iter()
            .filter_map(|r| {
                let of = |stage: &[u8]| r[1..][..9 * usize::from(r[0])].chunks(9).find(|p| stage.contains(&p[0])).map(|p| p[1..].iter().rev().copied().collect());
                Some((of(&[0, 7])?, of(&[1])?))
            })
            .collect();
        let (mut pairs, mut halves, mut wrong) = (0, 0, Vec::new());
        for (first, pixel) in &sets {
            let (Some((outputs, first)), Some((inputs, io))) = (programs.get(first), programs.get(pixel)) else { continue };
            let StageIo::Ps { inputs: entries, .. } = io else { panic!("no pixel program") };
            if !entries.iter().any(|i| i.fp16) {
                continue;
            }
            let read = entries.iter().filter(|i| i.usage == Usage::Generic).fold(0, |all, i| all | 1 << i.attr);
            let (link, attributes) = Link::of_attributes(outputs, &[], inputs, io, read).unwrap();
            pairs += 1;
            for i in entries.iter().filter(|i| i.fp16) {
                let location = attributes[usize::from(i.attr)].location.unwrap() as u8;
                // The row of the other program that is the parameter: the one with the attribute's first value.
                let Some(Output::Vertex(lead)) = link.fed().find(|(_, p)| p.location == location && p.component == 0).map(|f| f.0) else { panic!("no first half") };
                for h in 0..8 {
                    let ours = link.fed().find(|(_, p)| (p.location, p.component, p.half) == (location, h / 2, Some(h % 2 != 0))).map(|f| f.0);
                    let theirs = lower::output_half(first, outputs, lead / 4, h).map(|(row, col)| Output::Vertex(row * 4 + col));
                    if ours.is_some() && ours != theirs {
                        wrong.push(format!("half {h} of attribute {}: {ours:?}, {theirs:?}", i.attr));
                    }
                    halves += usize::from(ours.is_some());
                }
            }
        }
        eprintln!("{pairs} pairs of programs, {halves} halves");
        assert!(pairs > 0 && wrong.is_empty(), "{} wrong: {:#?}", wrong.len(), &wrong[..wrong.len().min(20)]);
    }

    #[test]
    fn elements_that_share_a_row_share_a_location() {
        let all = [el("A", 0, 3, 0, 2), el("B", 0, 3, 2, 2)];
        let link = Link::of(&all, &[], &all);
        assert_eq!(link.locations(), 1);
        assert_eq!(link.output(Output::Vertex(14)), Some(at(0, 2)));
    }
}
