//! 沿未切开的边铺平三角片。不可展曲面的闭环误差用最小二乘保角映射分摊，不在折角处另切一刀。
use super::{AtomicBool, DVec2, Face, check_cancel};

const CUT: &str = "选区无法无翻折地铺平，请沿闭合或弯折区域补充接缝后再展开";

fn next(edge: usize) -> usize { edge / 3 * 3 + (edge + 1) % 3 }

/// 从一个角沿两侧未切边遍历同一顶点的扇区。缝两侧即使原 GLB 共用顶点，也可拥有不同的 UV。
fn fan(start: usize, faces: &[Face], ids: &mut [usize], id: usize, stack: &mut Vec<usize>) -> bool {
    stack.push(start);
    let mut boundary = false;
    while let Some(corner) = stack.pop() {
        if ids[corner] != usize::MAX { continue; }
        ids[corner] = id;
        let links = faces[corner / 3].links;
        for adjacent in [links[corner % 3].map(next), links[(corner + 2) % 3]] {
            if let Some(other) = adjacent { stack.push(other); } else { boundary = true; }
        }
    }
    boundary
}

struct Row {
    ids: [usize; 3],
    weights: [DVec2; 3],
}

pub(super) fn unfold(faces: &[Face], islands: &[Vec<usize>], output: &mut [[DVec2; 3]],
    cancel: &AtomicBool) -> Result<(), String>
{
    let mut ids = vec![usize::MAX; 3 * faces.len()];
    let mut stack = Vec::new();
    for island in islands {
        let mut uv = Vec::new();
        let mut boundary = Vec::new();
        let mut rows = Vec::with_capacity(island.len());
        for &index in island {
            if rows.len() % 4096 == 0 { check_cancel(Some(cancel))?; }
            for k in 3*index..3*index+3 {
                if ids[k] != usize::MAX { continue; }
                if fan(k, faces, &mut ids, uv.len(), &mut stack) { boundary.push(uv.len()); }
                uv.push(DVec2::NAN);
            }
            // 分岛已按广度优先排序。除首面以外，每张面至少有一条边的两个端点已落在展开平面上。
            let mut points = faces[index].points;
            let mut corners = [0,1,2].map(|i| ids[3*index + i]);
            let base = (0..3).find(|&i| uv[corners[i]].is_finite() && uv[corners[(i+1)%3]].is_finite())
                .unwrap_or(0);
            points.rotate_left(base);
            corners.rotate_left(base);
            let [a,b,c] = corners;
            let [p,q,r] = points;
            let (u,v) = (q-p,r-p);
            // 复数乘法表示局部相似变换。负虚部对应 glTF 向下的 V 轴，平方残差按三角面积归一。
            let ratio = DVec2::new(u.dot(v), -u.cross(v).length()) / u.length_squared();
            if rows.is_empty() {
                uv[a] = DVec2::ZERO;
                uv[b] = DVec2::new(u.length(), 0.);
            }
            if uv[c].is_nan() { uv[c] = uv[a] + ratio.rotate(uv[b] - uv[a]); }
            let weights = [ratio - DVec2::X, -ratio, DVec2::X].map(|w| w / (-ratio.y).sqrt());
            rows.push(Row { ids: corners, weights });
        }
        if boundary.len() < 3 { return Err(CUT.into()); }
        // 两个相隔较远的边界角固定平移、旋转与缩放，闭合面必须先切出可用边界。
        let far = |from: usize| boundary.iter().copied().max_by(|&a,&b|
            uv[a].distance_squared(uv[from]).total_cmp(&uv[b].distance_squared(uv[from]))).unwrap();
        let a = far(boundary[0]);
        let b = far(a);
        relax(&rows, &mut uv, [a,b], cancel)?;
        for &index in island {
            let triangle = [0,1,2].map(|k| uv[ids[index * 3 + k]]);
            let [a,b,c] = triangle;
            if !a.is_finite() || !b.is_finite() || !c.is_finite() || (b-a).perp_dot(c-a) >= 0. {
                return Err(CUT.into());
            }
            output[index] = triangle;
        }
    }
    Ok(())
}

// 直接累加 A* A 的乘积，无须构造稠密矩阵。每个三角只访问三个 UV 顶点。
fn multiply(rows: &[Row], x: &[DVec2], out: &mut [DVec2]) {
    out.fill(DVec2::ZERO);
    for row in rows {
        let [a,b,c] = row.ids.map(|i| x[i]);
        let [p,q,r] = row.weights;
        let residual = p.rotate(a) + q.rotate(b) + r.rotate(c);
        for (&i, weight) in row.ids.iter().zip(row.weights) {
            out[i] += DVec2::new(weight.x, -weight.y).rotate(residual);
        }
    }
}

fn relax(rows: &[Row], uv: &mut [DVec2], pins: [usize; 2], cancel: &AtomicBool) -> Result<(), String> {
    let mut inv = vec![0.; uv.len()];
    for row in rows {
        for (&i, weight) in row.ids.iter().zip(row.weights) { inv[i] += weight.length_squared(); }
    }
    for value in &mut inv { *value = 1. / *value; }
    for pin in pins { inv[pin] = 0.; }
    let mut residual = vec![DVec2::ZERO; uv.len()];
    multiply(rows, uv, &mut residual);
    for r in &mut residual { *r = -*r; }
    let mut direction = residual.iter().zip(&inv).map(|(&r,&s)| r*s).collect::<Vec<_>>();
    let mut product = vec![DVec2::ZERO; uv.len()];
    let dot = |a: &[DVec2], b: &[DVec2]| a.iter().zip(b).map(|(x, y)| x.dot(*y)).sum::<f64>();
    let mut error = dot(&residual, &direction);
    let tolerance = uv[pins[0]].distance_squared(uv[pins[1]]) * (f32::EPSILON as f64).powi(2);
    // 对角预条件共轭梯度。可展曲面初值已经精确，直接结束；其余最多迭代复数未知量的维数。
    for _ in 0..uv.len()-2 {
        if error <= tolerance { break; }
        check_cancel(Some(cancel))?;
        multiply(rows, &direction, &mut product);
        let step = error / dot(&direction, &product);
        if !step.is_finite() || step <= 0. { return Err(CUT.into()); }
        let mut updated = 0.;
        for i in 0..uv.len() {
            uv[i] += direction[i] * step;
            residual[i] -= product[i] * step;
            updated += residual[i].length_squared() * inv[i];
        }
        for i in 0..uv.len() {
            direction[i] = residual[i] * inv[i] + direction[i] * (updated / error);
        }
        error = updated;
    }
    Ok(())
}
