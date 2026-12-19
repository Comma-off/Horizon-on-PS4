//! A test for the PS4, whose graphics chip stops at the sky's celestial draw and two like it, though
//! their vertex shaders, indices and number of values between the stages all pass on their own.
//! With `HORIZON_GPU_PROBE=1` in /data/horizon/debug.txt, the celestial quads are first drawn with
//! one part of the fragment shader at a time, then many times with the pass's own pipeline; the
//! driver's marks then say which draw stopped.

const DRAWS: u32 = 100;
/// gpu_probe.wgsl's, in the order drawn.
const FRAGMENTS: [&str; 7] = [
    "fs_values",
    "fs_uniform",
    "fs_branch",
    "fs_small_texture",
    "fs_atlas_load",
    "fs_atlas_level",
    "fs_atlas_sample",
];

pub(super) struct Probe(Vec<wgpu::RenderPipeline>);

impl Probe {
    /// With the celestial pass's own vertex shader, from `entities`, and its `blend`. `None` unless
    /// the test was asked for.
    pub(super) fn new(
        kept: &super::reuse::On<'_>,
        layout: &wgpu::PipelineLayout,
        entities: &wgpu::ShaderModule,
        vertex: &[Option<wgpu::VertexBufferLayout<'_>>],
        (format, blend): (wgpu::TextureFormat, wgpu::BlendState),
        depth_compare: wgpu::CompareFunction,
    ) -> Option<Self> {
        if !super::asked("HORIZON_GPU_PROBE") {
            return None;
        }
        let module = kept.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("GPU probe"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu_probe.wgsl").into()),
        });
        let pipeline = |fragment: &&str| {
            kept.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("GPU probe"),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: entities,
                    entry_point: Some("vs_sky"),
                    compilation_options: Default::default(),
                    buffers: vertex,
                },
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(depth_compare),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(*fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        log::info!("GPU probe: {DRAWS} draws each of {FRAGMENTS:?}, then the pass's own");
        Some(Self(FRAGMENTS.iter().map(pipeline).collect()))
    }

    /// With the celestial pass's bindings, vertices and indices set; leaves `own`, the
    /// pass's pipeline, bound.
    pub(super) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        range: std::ops::Range<u32>,
        own: &wgpu::RenderPipeline,
    ) {
        for pipeline in self.0.iter().chain([own]) {
            pass.set_pipeline(pipeline);
            for _ in 0..DRAWS {
                pass.draw_indexed(range.clone(), 0, 0..1);
            }
        }
    }
}
