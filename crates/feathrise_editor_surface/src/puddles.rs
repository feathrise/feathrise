//! 后台绘制局部积水笔迹，预览和保存共用同一套 R8 编码。
use bevy::asset::RenderAssetUsages; // CPU资产保留GPU上传用途。
use bevy::image::{
    CompressedImageFormats, ImageAddressMode, ImageFilterMode, ImageSampler,
    ImageSamplerDescriptor, ImageType,
};
use bevy::prelude::{Image, Vec2, Vec3, default};
use feathrise_editor_surface_model::puddles::PuddleSample;

pub(super) fn paint(
    pixels: &mut [u8],
    resolution: [u32; 2],
    min: [f32; 2],
    max: [f32; 2],
    from: Vec3,
    sample: PuddleSample,
) -> bool {
    // 只在有界后台任务执行。
    if !sample.radius.is_finite()
        || sample.radius <= 0.0
        || !sample.amount.is_finite()
        || sample.amount <= 0.0
    {
        return false;
    } // 非法输入保持原画布。
    let world_min = Vec2::from_array(min); // 首纹素世界坐标。
    let span = Vec2::from_array(max) - world_min; // 非正方场景两个轴分别换算。
    let from = Vec2::new(from.x, from.z); // 积水作者图使用世界XZ。
    let to = Vec2::new(sample.world.x, sample.world.z); // 高度不影响潜力分布。
    if !span.is_finite() || span.min_element() <= 0.0 || !from.is_finite() || !to.is_finite() {
        return false;
    } // 拒绝坏场景或命中。
    let step = span / Vec2::new((resolution[0] - 1) as f32, (resolution[1] - 1) as f32); // 端点对齐。
    let lower = ((from.min(to) - Vec2::splat(sample.radius) - world_min) / step)
        .floor()
        .max(Vec2::ZERO); // 裁剪局部起点。
    let upper = ((from.max(to) + Vec2::splat(sample.radius) - world_min) / step)
        .ceil()
        .min(Vec2::new(
            (resolution[0] - 1) as f32,
            (resolution[1] - 1) as f32,
        )); // 裁剪局部终点。
    if lower.x > upper.x || lower.y > upper.y {
        return false;
    } // 圆刷完全离图。
    let segment = to - from; // 两个后台块之间连续连接。
    let denominator = segment.length_squared().max(f32::EPSILON); // 单击退化圆刷，不除零。
    let mut changed = false; // 只有真实字节变化才创建历史。
    for z in lower.y as u32..=upper.y as u32 {
        // 每个候选纹素只访问一次。
        for x in lower.x as u32..=upper.x as u32 {
            // 无逐像素BTreeMap或临时分配。
            let point = world_min + Vec2::new(x as f32, z as f32) * step; // 当前纹素世界位置。
            let projection = ((point - from).dot(segment) / denominator).clamp(0.0, 1.0); // 最近线段投影。
            let distance = point.distance(from + segment * projection); // 圆头连续笔迹精确距离。
            if distance >= sample.radius {
                continue;
            } // 扩展包围盒外角不着色。
            let index = (z * resolution[0] + x) as usize; // 行优先R8地址。
            let target = if sample.erase { 0.0 } else { 255.0 }; // 擦除禁止积水，绘制增加潜力。
            let factor = (sample.amount * (1.0 - distance / sample.radius)).clamp(0.0, 1.0); // 公共线性柔边语义。
            let next =
                (pixels[index] as f32 + (target - pixels[index] as f32) * factor).round() as u8; // 保留独立R8精度。
            changed |= next != pixels[index]; // 零变化不发布新作者版本。
            pixels[index] = next; // 当前后台独占写侧。
        } // 完成一行。
    } // 完成局部矩形。
    changed // 主线程只需常数大小变化标志。
} // 结束无额外像素内存笔刷。

// 积水预览复用正式保存的R8全Mip编码，保证F12远景与保存后运行时一致。
pub(super) fn build(source: &[u8], resolution: [u32; 2]) -> Result<Image, String> {
    // 仅在单在途后台任务调用。
    let bytes = feathrise_editor_assets::ktx2::encode_r8(source, resolution)?; // 与保存产物共用同一Mip过滤算法。
    Image::from_buffer(
        // 图像解码与全Mip分配均在后台完成。
        &bytes,                       // 完整本次R8 KTX2字节。
        ImageType::Extension("ktx2"), // 使用Bevy正式KTX2解码器。
        CompressedImageFormats::NONE, // R8未压缩，不依赖显卡压缩格式。
        false,                        // 潜力是线性数据，禁止sRGB转换。
        ImageSampler::Descriptor(ImageSamplerDescriptor {
            // 世界端点不循环采样。
            address_mode_u: ImageAddressMode::ClampToEdge, // X轴边缘固定。
            address_mode_v: ImageAddressMode::ClampToEdge, // Z轴边缘固定。
            address_mode_w: ImageAddressMode::ClampToEdge, // 单层二维纹理。
            mag_filter: ImageFilterMode::Linear,           // 近处潜力平滑插值。
            min_filter: ImageFilterMode::Linear,           // 远景缩小保持连续覆盖。
            mipmap_filter: ImageFilterMode::Linear,        // 与正式KTX2相同的跨Mip混合。
            ..default()                                    // 其他采样选项沿用引擎默认。
        }), // 完整线性采样器。
        RenderAssetUsages::default(), // 主世界持有CPU结果并交给GPU上传。
    )
    .map_err(|error| format!("积水预览KTX2解码失败：{error}")) // 失败保留前一完整图像与作者草稿。
} // 结束同源预览构建。
