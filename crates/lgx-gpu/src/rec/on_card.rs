//! Card tests of two things drawing leans on: push words that outlive a change of pipeline (`LGX_LEAN_DRAWS`), and
//! 13 vectors from each of a mesh group's 128 vertices. Programs of their own that write only
//! into a buffer of the test's, without loops: nothing here can hang. They skip without a card.

use ash::vk;
use lgx_vk::HostBuffer;
use lgx_vk::pipeline::{Blend, GraphicsState, Pipeline, glslc};
use lgx_vk::spirv::{Module, pipeline_with};

use super::held::Card as Sends;
use super::state::ListState;
use crate::host::Host;
use crate::pso::spirv::WORDS;
use crate::tex::on_card::Card;

const W: u32 = 32;

/// A pipeline of GLSL programs, in the heaps' mode as the title's are, without targets.
pub(super) fn pipeline(host: &Host, stages: &[(vk::ShaderStageFlags, &str, String)]) -> Pipeline {
    let words: Vec<Vec<u32>> = stages.iter().map(|(_, kind, src)| glslc(src, kind).unwrap()).collect();
    let modules: Vec<Module> = stages.iter().zip(&words).map(|(s, w)| Module { stage: s.0, words: w, wave64: false }).collect();
    let state = GraphicsState { targets: Vec::new(), ..GraphicsState::simple(vk::Format::UNDEFINED, Blend::OPAQUE) };
    let compute = stages[0].0 == vk::ShaderStageFlags::COMPUTE;
    pipeline_with(&host.dev, &modules, (!compute).then_some(&state), 0).unwrap()
}

fn begin_pass(host: &Host, cb: vk::CommandBuffer) {
    let d = &host.dev.raw;
    let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: W, height: W } };
    // SAFETY: a recording command buffer of this thread, outside a pass.
    unsafe {
        d.cmd_begin_rendering(cb, &vk::RenderingInfo::default().render_area(area).layer_count(1));
        d.cmd_set_viewport(cb, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: W as f32, height: W as f32, min_depth: 0.0, max_depth: 1.0 }]);
        d.cmd_set_scissor(cb, 0, &[area]);
        d.cmd_set_blend_constants(cb, &[0.0; 4]);
        d.cmd_set_stencil_reference(cb, vk::StencilFaceFlags::FRONT_AND_BACK, 0);
        d.cmd_set_primitive_topology(cb, vk::PrimitiveTopology::TRIANGLE_LIST);
    }
}

fn barrier(host: &Host, cb: vk::CommandBuffer) {
    let all = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    lgx_vk::submit::barrier(&host.dev.raw, cb, all.0, all.1, all.0, all.1);
}

/// The push words a program finds are the ones sent before its pipeline was bound, while another was: two compute
/// pipelines, then two graphics ones in one pass. Check both unchanged and partially updated data.
#[test]
fn push_words_outlive_a_change_of_pipeline() {
    check_push(false);
    check_push(true);
}

fn check_push(partial: bool) {
    let Some(card) = Card::get() else { return };
    let host = card.host;
    crate::mem::title().reserve_g().unwrap();
    if host.dev.buffer_route.is_none() || host.memory.heap().is_none() {
        return println!("skipped: no descriptor buffers");
    }
    let out = HostBuffer::new(&host.dev, 4 * 1024, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS, false).unwrap();
    // SAFETY: the buffer's words, before the card runs.
    unsafe { out.ptr.write_bytes(0, 4 * 1024) };
    // (Unrolled by the compiler or not, the loop is of a fixed count.)
    let body = |k: u32| format!("Out o = Out(uvec2(p.w[0], p.w[1])); for (int i = 0; i < {WORDS}; i++) o.w[{} + i] = p.w[i] ^ {k}u;", k * 256);
    let head = format!("#version 460\n#extension GL_EXT_buffer_reference : require\n#extension GL_EXT_buffer_reference_uvec2 : require\nlayout(buffer_reference, std430) buffer Out {{ uint w[]; }};\nlayout(push_constant) uniform P {{ uint w[{WORDS}]; }} p;\n");
    let compute = |k| pipeline(host, &[(vk::ShaderStageFlags::COMPUTE, "comp", format!("{head}layout(local_size_x = 1) in;\nvoid main() {{ {} }}", body(k)))]);
    let whole = "#version 460\nvoid main() { gl_Position = vec4(vec2((gl_VertexIndex << 1) & 2, gl_VertexIndex & 2) * 2.0 - 1.0, 0.0, 1.0); }";
    let draw = |k| pipeline(host, &[(vk::ShaderStageFlags::VERTEX, "vert", whole.into()), (vk::ShaderStageFlags::FRAGMENT, "frag", format!("{head}void main() {{ {} }}", body(k)))]);
    let pipelines = [compute(0), compute(1), draw(2), draw(3)];
    let mut words: [u32; WORDS] = std::array::from_fn(|i| 0xA500_0000 | i as u32 * 0x101);
    (words[0], words[1]) = (out.addr as u32, (out.addr >> 32) as u32);
    let mut sends = 0;
    let mut expected = [words; 4];
    if partial {
        expected[1][5] ^= 0x5555;
        expected[3][7] ^= 0xaaaa;
        expected[3][WORDS - 1] ^= 0x7777;
    }
    card.run(|cb| {
        let (mut s, mut to) = (ListState::new(0), Sends(host, cb));
        s.record_into(Some(cb));
        s.held.lean = true;
        s.held.partial = partial;
        let d = &host.dev.raw;
        for (k, p) in pipelines.iter().enumerate() {
            let point = if k < 2 { vk::PipelineBindPoint::COMPUTE } else { vk::PipelineBindPoint::GRAPHICS };
            if k == 2 {
                begin_pass(host, cb);
            }
            s.bind_pipeline(&mut to, point, p.raw);
            s.send_words(&mut to, point, expected[k]);
            s.send_words(&mut to, point, expected[k]);
            // SAFETY: a recording command buffer; the pass was begun for the draws.
            unsafe { if k < 2 { d.cmd_dispatch(cb, 1, 1, 1) } else { d.cmd_draw(cb, 3, 1, 0, 0) } };
        }
        // SAFETY: the pass begun above.
        unsafe { d.cmd_end_rendering(cb) };
        barrier(host, cb);
        sends = s.stats.user_sends;
        assert_eq!(s.batch.push_words, (2 * WORDS + if partial { 1 + WORDS - 7 } else { 0 }) as u64);
    });
    assert_eq!(sends, if partial { 4 } else { 2 });
    for k in 0..4 {
        // SAFETY: the buffer's words; the card is done.
        let got = unsafe { out.ptr.cast::<[u32; WORDS]>().byte_add(k * 1024).read() };
        for i in 0..WORDS {
            assert_eq!(got[i] ^ k as u32, expected[k][i], "word {i} as program {k} found it");
        }
    }
}

/// A strip over the whole target from one mesh group of 128 vertices and 126 triangles, each vertex with 13 vectors
/// beside its position. Each pixel compares all 13 with what they are at its place.
#[test]
fn thirteen_vectors_of_128_vertices_arrive() {
    let Some(card) = Card::get() else { return };
    let host = card.host;
    let (Some(mesh), Some(_)) = (host.dev.mesh.as_ref(), host.dev.heap.as_ref()) else { return println!("skipped: no mesh shaders or heaps") };
    let out = HostBuffer::new(&host.dev, 64, vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS, false).unwrap();
    // SAFETY: the buffer's words, before the card runs.
    unsafe { out.ptr.cast::<[u32; 2]>().write([0x1fff, 0]) };
    let ms = "#version 460\n#extension GL_EXT_mesh_shader : require\n\
        layout(local_size_x = 128) in;\n\
        layout(triangles, max_vertices = 128, max_primitives = 126) out;\n\
        layout(location = 0) out vec4 o[][13];\n\
        void main() {\n\
            SetMeshOutputsEXT(128, 126);\n\
            uint i = gl_LocalInvocationIndex;\n\
            float x = float(i / 2) / 63.0, y = float(i & 1);\n\
            gl_MeshVerticesEXT[i].gl_Position = vec4(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);\n\
            for (int k = 0; k < 13; k++) o[i][k] = vec4(k, x, y, 2 * k + x);\n\
            if (i < 126) gl_PrimitiveTriangleIndicesEXT[i] = uvec3(i, i + 1, i + 2);\n\
        }";
    let same: String = (0..13).map(|k| format!("if (distance(o[{k}], vec4({k}, at, 2 * {k} + at.x)) < 1e-3) right |= {}u;\n", 1 << k)).collect();
    let ps = format!(
        "#version 460\n#extension GL_EXT_buffer_reference : require\n#extension GL_EXT_buffer_reference_uvec2 : require\n\
        layout(buffer_reference, std430) buffer Out {{ uint right, pixels; }};\n\
        layout(push_constant) uniform P {{ uvec2 to; }} p;\n\
        layout(location = 0) in vec4 o[13];\n\
        void main() {{\nvec2 at = gl_FragCoord.xy / {W}.0;\nuint right = 0;\n{same}\
        Out t = Out(p.to);\natomicAnd(t.right, right);\natomicAdd(t.pixels, 1);\n}}"
    );
    let made = pipeline(host, &[(vk::ShaderStageFlags::MESH_EXT, "mesh", ms.into()), (vk::ShaderStageFlags::FRAGMENT, "frag", ps)]);
    card.run(|cb| {
        begin_pass(host, cb);
        // SAFETY: a recording command buffer inside the pass just begun, with a mesh pipeline.
        unsafe {
            host.dev.raw.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, made.raw);
            lgx_vk::spirv::push(host.dev.heap.as_ref().unwrap(), cb, &[out.addr as u32, (out.addr >> 32) as u32]);
            mesh.cmd_draw_mesh_tasks(cb, 1, 1, 1);
            host.dev.raw.cmd_end_rendering(cb);
        }
        barrier(host, cb);
    });
    // SAFETY: the buffer's words; the card is done.
    let [right, pixels] = unsafe { out.ptr.cast::<[u32; 2]>().read() };
    assert_eq!((right, pixels), (0x1fff, W * W), "right in every pixel (a bit a vector), and pixels drawn");
}

/// What a small step costs the card, by the wait between steps and by where its constants lie: `cargo test --release
/// -p lgx-gpu step_times -- --ignored --nocapture` on an idle machine. Every step finds its constants through tables, as
/// the title's programs do, each at an address of its own.
#[test]
#[ignore = "a measurement"]
fn step_times() {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    const STEPS: u32 = 512;
    const EACH: u64 = 4096;
    let Some(card) = Card::get() else { return };
    let host = card.host;
    let d = &host.dev.raw;
    let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS;
    let out = HostBuffer::new(&host.dev, 1 << 20, usage, true).unwrap();
    let tables = [false, true].map(|vram| {
        let b = HostBuffer::new(&host.dev, u64::from(STEPS) * EACH, usage, vram).unwrap();
        // Links 1 KiB apart: word pairs that hold the next one's address, the last the constants'.
        for at in (0..u64::from(STEPS) * EACH).step_by(1024) {
            // SAFETY: inside the buffer; the card does not use it yet.
            unsafe { b.ptr.add(at as usize).cast::<u64>().write(b.addr + (at & !(EACH - 1)) + (at + 1024) % EACH) };
        }
        b
    });
    let head = "#version 460\n#extension GL_EXT_buffer_reference : require\n#extension GL_EXT_buffer_reference_uvec2 : require\n\
        layout(buffer_reference, std430) readonly buffer T { uvec2 next; uint w[]; };\nlayout(buffer_reference, std430) buffer O { uint w[]; };\n\
        layout(push_constant) uniform P { uvec2 to; uvec2 table; } p;\n\
        uint constants() { uvec2 a = p.table; HOPS return T(a).w[4]; }\n";
    let with = |hops: usize, body: &str| {
        let read = if hops == 0 { "return p.to.x;".to_owned() } else { "a = T(a).next; ".repeat(hops - 1) };
        format!("{}{body}", head.replace("HOPS", &read))
    };
    let compute = |hops| pipeline(host, &[(vk::ShaderStageFlags::COMPUTE, "comp", with(hops, "layout(local_size_x = 64) in;\nvoid main() { O(p.to).w[gl_LocalInvocationIndex] = constants(); }"))]);
    let vs = "void main() { float c = float(constants() & 1u) * 1e-6; gl_Position = vec4(vec2(gl_VertexIndex % 3, gl_VertexIndex % 2) * 0.05 + c, 0.0, 1.0); }";
    let ps = "layout(early_fragment_tests) in;\nvoid main() { if (constants() == 77u) O(p.to).w[0] = 1u; }";
    let draw = |hops| pipeline(host, &[(vk::ShaderStageFlags::VERTEX, "vert", with(hops, vs)), (vk::ShaderStageFlags::FRAGMENT, "frag", with(hops, ps))]);
    let shaders = S::PRE_RASTERIZATION_SHADERS | S::FRAGMENT_SHADER | S::COMPUTE_SHADER;
    let reads = A::SHADER_READ | A::UNIFORM_READ;
    let waits: [(&str, Option<(S, A, S, A)>); 5] = [
        ("no wait", None),
        ("compute to compute", Some((S::COMPUTE_SHADER, A::SHADER_WRITE, S::COMPUTE_SHADER, reads | A::SHADER_WRITE))),
        ("compute to every shader", Some((S::COMPUTE_SHADER, A::SHADER_WRITE, shaders, reads))),
        ("every shader to every shader", Some((shaders, A::SHADER_WRITE, shaders, reads | A::SHADER_WRITE))),
        ("full", Some((S::ALL_COMMANDS, A::MEMORY_WRITE, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE))),
    ];
    // SAFETY: plain creation and queries on a live device, for this test alone.
    let (pool, period) = unsafe {
        (
            d.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2 + STEPS), None).unwrap(),
            f64::from(host.dev.instance.get_physical_device_properties(host.dev.pd).limits.timestamp_period),
        )
    };
    // Whether the waits are for one buffer by name (`LGX_NAMED_BARRIERS`).
    let by_name = std::cell::Cell::new(false);
    let time = |made: &Pipeline, draws: bool, table: &HostBuffer, wait: Option<(S, A, S, A)>, stamps: bool| {
        let mut times: Vec<f64> = (0..11)
            .map(|_| {
                card.run(|cb| {
                    let point = if draws { vk::PipelineBindPoint::GRAPHICS } else { vk::PipelineBindPoint::COMPUTE };
                    let (mut s, mut to) = (ListState::new(0), Sends(host, cb));
                    s.record_into(Some(cb));
                    // SAFETY: a recording command buffer; stamps of this test's pool.
                    unsafe {
                        d.cmd_reset_query_pool(cb, pool, 0, 2 + STEPS);
                        barrier(host, cb);
                        d.cmd_write_timestamp2(cb, S::ALL_COMMANDS, pool, 0);
                    }
                    if draws {
                        begin_pass(host, cb);
                    }
                    s.bind_pipeline(&mut to, point, made.raw);
                    for k in 0..STEPS {
                        let (o, t) = (out.addr + u64::from(k) * 1024, table.addr + u64::from(k) * EACH);
                        let mut words = [0u32; WORDS];
                        words[..4].copy_from_slice(&[o as u32, (o >> 32) as u32, t as u32, (t >> 32) as u32]);
                        s.send_words(&mut to, point, words);
                        // SAFETY: a recording command buffer, inside the pass for draws.
                        unsafe {
                            if draws { d.cmd_draw(cb, 300, 1, 0, 0) } else { d.cmd_dispatch(cb, 1, 1, 1) }
                            if stamps {
                                d.cmd_write_timestamp2(cb, S::ALL_COMMANDS, pool, 2 + k);
                            }
                        }
                        match wait {
                            Some((a, b, c, e)) if by_name.get() => lgx_vk::submit::barrier_on(d, cb, &[out.buffer], &[], (a, b), (c, e)),
                            Some((a, b, c, e)) => lgx_vk::submit::barrier(d, cb, a, b, c, e),
                            None => {}
                        }
                    }
                    // SAFETY: as above.
                    unsafe {
                        if draws {
                            d.cmd_end_rendering(cb);
                        }
                        d.cmd_write_timestamp2(cb, S::ALL_COMMANDS, pool, 1);
                    }
                    barrier(host, cb);
                });
                let mut t = [0u64; 2];
                // SAFETY: both stamps were written: the card is done.
                unsafe { d.get_query_pool_results(pool, 0, &mut t, vk::QueryResultFlags::TYPE_64 | vk::QueryResultFlags::WAIT).unwrap() };
                (t[1] - t[0]) as f64 * period / 1e3 / f64::from(STEPS)
            })
            .collect();
        times.sort_by(f64::total_cmp);
        times[5]
    };
    println!("us a step, constants in RAM | on the card");
    for hops in [0, 1, 3] {
        let (c, v) = (compute(hops), draw(hops));
        for (what, wait) in waits {
            let [ram, own] = [0, 1].map(|k| time(&c, false, &tables[k], wait, false));
            println!("dispatch, {hops} reads in a row, {what:30} {ram:7.2} | {own:7.2}");
        }
        by_name.set(true);
        for (what, wait) in &waits[1..4] {
            let [ram, own] = [0, 1].map(|k| time(&c, false, &tables[k], *wait, false));
            println!("dispatch, {hops} reads in a row, by name: {what:21} {ram:7.2} | {own:7.2}");
        }
        by_name.set(false);
        let [ram, own] = [0, 1].map(|k| time(&c, false, &tables[k], waits[2].1, true));
        println!("dispatch, {hops} reads in a row, every shader, a stamp each  {ram:7.2} | {own:7.2}");
        let [ram, own] = [0, 1].map(|k| time(&v, true, &tables[k], None, false));
        println!("draw,     {hops} reads in a row, {:30} {ram:7.2} | {own:7.2}", "no wait");
    }
    // SAFETY: the card is done with it.
    unsafe { d.destroy_query_pool(pool, None) };
}
