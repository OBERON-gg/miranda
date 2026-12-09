//! Draws a frame's [`super::Ui`] onto the swap chain's buffer: one instanced
//! draw, six corners per box, letter or picture. A box's shape is worked out
//! in the pixel shader (a rounded rectangle's distance, smoothed over one
//! pixel); letters and pictures come from the atlas. Premultiplied blending,
//! in the picture's own (sRGB) values, as a browser blends; a float picture
//! gets linear values.
//!
//! Costs nothing unless something is shown: the caller records it only then.
//! Each presenter command-list slot has its own buffer of boxes, as the
//! composer's descriptors are (`crate::compose`): a slot comes back only
//! when the card is done with it. The atlas is uploaded only when a letter
//! or picture was added to it.

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::atlas::SIZE;
use super::{Inst, Ui};
use crate::host::{Host, HostList, transition};

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=4, b0), SRV(t0), DescriptorTable(SRV(t1), visibility=SHADER_VISIBILITY_PIXEL), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, visibility=SHADER_VISIBILITY_PIXEL)"
struct Inst { float4 rect; float4 uv; float4 fill; float4 border; float4 radii; float4 params; };
StructuredBuffer<Inst> insts : register(t0);
Texture2D<float4> atlas : register(t1);
SamplerState smooth_ : register(s0);
cbuffer Frame : register(b0) { float2 screen; float2 atlas_size; };
struct V {
    float4 at : SV_Position;
    float2 px : TEXCOORD0;
    float2 uv : TEXCOORD1;
    nointerpolation uint id : TEXCOORD2;
};
static const uint CORNER[6] = { 0, 1, 2, 2, 1, 3 };
[RootSignature(RS)]
V vs(uint vertex : SV_VertexID, uint instance : SV_InstanceID) {
    Inst i = insts[instance];
    uint k = CORNER[vertex % 6];
    float2 t = float2(k & 1, k >> 1);
    // A box grows by a pixel so that its smoothed edge is drawn whole.
    float grow = i.params.y < 0.5 ? 1.0 : 0.0;
    float2 p = lerp(i.rect.xy - grow, i.rect.zw + grow, t);
    V v;
    v.at = float4(p / screen * float2(2, -2) + float2(-1, 1), 0, 1);
    v.px = p;
    v.uv = lerp(i.uv.xy, i.uv.zw, t) / atlas_size;
    v.id = instance;
    return v;
}
float rounded(float2 p, float2 half_, float r) {
    float2 q = abs(p) - half_ + r;
    return length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
}
float3 linear_(float3 c) {
    return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4);
}
[RootSignature(RS)]
float4 ps(V v) : SV_Target {
    Inst i = insts[v.id];
    float4 c;
    if (i.params.y < 0.5) {
        float2 half_ = (i.rect.zw - i.rect.xy) * 0.5;
        float2 p = v.px - (i.rect.xy + half_);
        // The corner's radius: top left, top right, bottom right, bottom left (y grows down).
        float r = p.x < 0 ? (p.y < 0 ? i.radii.x : i.radii.w) : (p.y < 0 ? i.radii.y : i.radii.z);
        r = min(r, min(half_.x, half_.y));
        float d = rounded(p, half_, r);
        float cover = saturate(0.5 - d);
        float inside = i.params.x > 0 ? saturate(0.5 - (d + i.params.x)) : 1.0;
        c = lerp(i.border, i.fill, inside) * cover;
    } else {
        c = atlas.SampleLevel(smooth_, v.uv, 0) * i.fill;
    }
#if LINEAR
    if (c.a > 0) c.rgb = linear_(c.rgb / c.a) * c.a;
#endif
    return c;
}
"#;

/// A slot's buffer of boxes, mapped for good.
struct Slot {
    buffer: ID3D12Resource,
    mapped: *mut Inst,
    room: usize,
}

pub(crate) struct Pass {
    format: DXGI_FORMAT,
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    views: ID3D12DescriptorHeap,
    atlas: ID3D12Resource,
    /// The atlas generation in the texture; 0: nothing yet (the texture still to copy into).
    uploaded: u64,
    slots: Vec<Option<Slot>>,
}
// SAFETY: D3D12 objects are free-threaded; the mapped pointers are used only by the owner.
unsafe impl Send for Pass {}

fn linear(format: DXGI_FORMAT) -> bool {
    matches!(format, DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R32G32B32A32_FLOAT)
}

fn compile(format: DXGI_FORMAT, entry: &str, target: &str) -> windows::core::Result<ID3DBlob> {
    let source = format!("#define LINEAR {}\n{SOURCE}", u8::from(linear(format)));
    crate::hlsl::blob(&crate::hlsl::compile_for("overlay", &source, entry, target)?)
}

impl Pass {
    /// The pipeline for a picture of `format`: compiled here, so made off the frame's thread.
    pub(crate) fn new(device: &ID3D12Device, format: DXGI_FORMAT) -> windows::core::Result<Pass> {
        let (vs, ps) = (compile(format, "vs", "vs_5_1")?, compile(format, "ps", "ps_5_1")?);
        // SAFETY: the blobs' own bytes, alive through the calls; descriptions of our own.
        unsafe {
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&vs))?;
            let code = |b: &ID3DBlob| D3D12_SHADER_BYTECODE { pShaderBytecode: b.GetBufferPointer(), BytecodeLength: b.GetBufferSize() };
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs),
                PS: code(&ps),
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            desc.RTVFormats[0] = format;
            let blend = &mut desc.BlendState.RenderTarget[0];
            blend.BlendEnable = true.into();
            blend.SrcBlend = D3D12_BLEND_ONE;
            blend.DestBlend = D3D12_BLEND_INV_SRC_ALPHA;
            blend.BlendOp = D3D12_BLEND_OP_ADD;
            blend.SrcBlendAlpha = D3D12_BLEND_ONE;
            blend.DestBlendAlpha = D3D12_BLEND_INV_SRC_ALPHA;
            blend.BlendOpAlpha = D3D12_BLEND_OP_ADD;
            blend.RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let pso: ID3D12PipelineState = device.CreateGraphicsPipelineState(&desc)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            let mut atlas: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(SIZE),
                    Height: SIZE,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut atlas,
            )?;
            let atlas = atlas.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            device.CreateShaderResourceView(Some(&atlas), None, views.GetCPUDescriptorHandleForHeapStart());
            Ok(Pass { format, root, pso, views, atlas, uploaded: 0, slots: Vec::new() })
        }
    }

    pub(crate) fn format(&self) -> DXGI_FORMAT {
        self.format
    }

    /// Room for `n` boxes in `slot`'s buffer: the slot is not in flight.
    fn slot(&mut self, device: &ID3D12Device, slot: usize, n: usize) -> windows::core::Result<&Slot> {
        while self.slots.len() <= slot {
            self.slots.push(None);
        }
        if self.slots[slot].as_ref().is_none_or(|s| s.room < n) {
            let room = n.next_power_of_two().max(256);
            let buffer = upload(device, (room * size_of::<Inst>()) as u64)?;
            let mut mapped = std::ptr::null_mut();
            // SAFETY: an upload buffer, mapped for its life.
            unsafe { buffer.Map(0, None, Some(&mut mapped))? };
            self.slots[slot] = Some(Slot { buffer, mapped: mapped.cast(), room });
        }
        Ok(self.slots[slot].as_ref().expect("made above"))
    }

    /// Records `ui` onto `back` (in `COPY_DEST`, left so) in `list`, which uses presenter slot `slot`.
    pub(crate) fn record(
        &mut self,
        host: &Host,
        slot: usize,
        list: &HostList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        ui: &Ui,
    ) -> windows::core::Result<()> {
        if ui.insts.is_empty() {
            return Ok(());
        }
        let cmds = &list.list;
        // SAFETY: an open list; our own live resources; the slot's buffer is not in flight.
        unsafe {
            if self.uploaded != ui.atlas.generation {
                let pitch = SIZE as usize * 4;
                let staging = upload(&host.device, (pitch * SIZE as usize) as u64)?;
                let mut mapped = std::ptr::null_mut();
                staging.Map(0, None, Some(&mut mapped))?;
                std::ptr::copy_nonoverlapping(ui.atlas.texels.as_ptr(), mapped.cast::<u8>(), ui.atlas.texels.len());
                staging.Unmap(0, None);
                if self.uploaded != 0 {
                    cmds.ResourceBarrier(&[transition(&self.atlas, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
                }
                let dst = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.atlas),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                let src = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&staging),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                                Width: SIZE,
                                Height: SIZE,
                                Depth: 1,
                                RowPitch: pitch as u32,
                            },
                        },
                    },
                };
                cmds.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
                cmds.ResourceBarrier(&[transition(&self.atlas, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]);
                list.keep(&staging);
                self.uploaded = ui.atlas.generation;
            }
            let s = self.slot(&host.device, slot, ui.insts.len())?;
            std::ptr::copy_nonoverlapping(ui.insts.as_ptr(), s.mapped, ui.insts.len());
            let address = s.buffer.GetGPUVirtualAddress();
            list.keep(&s.buffer);
            // A pass dropped (the picture's format changed) while a list still uses it.
            list.keep(&self.atlas);
            list.keep(&self.views);
            list.keep(&self.pso);
            list.keep(&self.root);
            cmds.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            let rtv = host.rtv(Some(back), None);
            cmds.OMSetRenderTargets(1, Some(&rtv), false, None);
            cmds.SetDescriptorHeaps(&[Some(self.views.clone())]);
            cmds.SetGraphicsRootSignature(&self.root);
            cmds.SetPipelineState(&self.pso);
            let constants = [width as f32, height as f32, SIZE as f32, SIZE as f32].map(f32::to_bits);
            cmds.SetGraphicsRoot32BitConstants(0, 4, constants.as_ptr().cast(), 0);
            cmds.SetGraphicsRootShaderResourceView(1, address);
            cmds.SetGraphicsRootDescriptorTable(2, self.views.GetGPUDescriptorHandleForHeapStart());
            cmds.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            cmds.RSSetViewports(&[D3D12_VIEWPORT { Width: width as f32, Height: height as f32, MaxDepth: 1.0, ..Default::default() }]);
            cmds.RSSetScissorRects(&[windows::Win32::Foundation::RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 }]);
            cmds.DrawInstanced(6, ui.insts.len() as u32, 0, 0);
            cmds.ResourceBarrier(&[transition(back, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
        }
        Ok(())
    }
}

fn upload(device: &ID3D12Device, bytes: u64) -> windows::core::Result<ID3D12Resource> {
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: a plain buffer description.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_GENERIC_READ,
            None,
            &mut made,
        )?;
    }
    made.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))
}

#[cfg(test)]
mod tests {
    use super::super::{Face, hex};
    use super::*;

    /// Draws on a cleared texture and reads it back: the box's inside, its
    /// rim, a corner left clear by the rounding, and a letter's pixels.
    #[test]
    fn draws_boxes_and_letters_on_the_card() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping overlay readback: no D3D12 device");
            return;
        };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let (w, h) = (64u32, 32u32);
        let mut pass = Pass::new(&host.device, format).expect("pipeline");
        let mut ui = Ui::new();
        ui.begin(1080, 1.0);
        // Opaque red inside, opaque white rim of 2, radius 8, on the left half.
        ui.framed(0.0, 0.0, 32.0, 32.0, 8.0, hex(0xFF0000, 1.0), hex(0xFFFFFF, 1.0), 2.0);
        // A letter on the right half, half-transparent green over blue.
        ui.text(Face::MonoBold, 24.0, 36.0, 0.0, hex(0x00FF00, 0.5), "W");
        let mut target = None;
        // SAFETY: test-only calls on a live device and an open list.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: u64::from(w),
                        Height: h,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: format,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut target,
                )
                .unwrap();
            let target: ID3D12Resource = target.unwrap();
            let list = host.new_list().unwrap();
            let cmds = &list.list;
            cmds.ClearRenderTargetView(host.rtv(Some(&target), None), &[0.0, 0.0, 1.0, 1.0], None);
            cmds.ResourceBarrier(&[transition(&target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
            pass.record(host, 0, &list, &target, (w, h), &ui).unwrap();
            cmds.ResourceBarrier(&[transition(&target, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let (buffer, footprint) = crate::capture::read_back(&host.device, cmds, &target).unwrap();
            list.close();
            host.execute(&[&list]);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let base = mapped.cast::<u8>().add(footprint.Offset as usize);
            let pitch = footprint.Footprint.RowPitch as usize;
            let px = |x: usize, y: usize| -> [u8; 4] { std::slice::from_raw_parts(base.add(y * pitch + x * 4), 4).try_into().unwrap() };
            let inside = px(16, 16);
            let rim = px(16, 0);
            let corner = px(0, 0);
            let letter_max = (36..64).flat_map(|x| (0..32).map(move |y| (x, y))).map(|(x, y)| px(x, y)).max_by_key(|p| p[1]).unwrap();
            let letter_red = (36..64).flat_map(|x| (0..32).map(move |y| (x, y))).map(|(x, y)| px(x, y)[0]).max().unwrap();
            buffer.Unmap(0, None);
            eprintln!("inside {inside:?} rim {rim:?} corner {corner:?} letter {letter_max:?}");
            assert_eq!(inside, [255, 0, 0, 255], "the box's inside");
            assert_eq!(rim, [255, 255, 255, 255], "the rim, two pixels at the top");
            assert_eq!(corner, [0, 0, 255, 255], "the rounded corner leaves the blue");
            assert!(letter_max[1].abs_diff(128) <= 2, "half-transparent green at the letter's full cover: {letter_max:?}");
            assert!(letter_max[2].abs_diff(128) <= 2, "blended: half the blue left under it: {letter_max:?}");
            assert_eq!(letter_red, 0, "nothing of the box on the letter's half");
        }
    }
}
