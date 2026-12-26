//! Evaluation of the ICC lookup table stages as decoded by Moxcms.
use super::{CmsError, D50, err};
use moxcms::{
    DataColorSpace, LutStore, LutType, LutWarehouse, Matrix3d, ToneCurveEvaluator, ToneReprCurve,
    Vector3,
};

type CurveEval = Box<dyn ToneCurveEvaluator + Send + Sync>;

enum Stage {
    Matrix(Matrix3d, [f64; 3]),
    Curves(Vec<CurveEval>),
    Tables(LutStore, usize, usize),
    Grid(Grid),
}

pub(super) struct Grid {
    store: LutStore,
    shape: Vec<usize>,
    outputs: usize,
    tetrahedral: bool,
}

fn table_len(table: &LutStore) -> usize {
    match table {
        LutStore::Store8(v) => v.len(),
        LutStore::Store16(v) => v.len(),
    }
}

fn atom(table: &LutStore, index: usize) -> f32 {
    match table {
        LutStore::Store8(v) => f32::from(v[index]) / 255.0,
        LutStore::Store16(v) => f32::from(v[index]) / 65_535.0,
    }
}

fn coordinate(value: f32, length: usize) -> (usize, f32) {
    let offset = value.clamp(0.0, 1.0) * (length - 1) as f32;
    let low = (offset as usize).min(length - 2);
    (low, offset - low as f32)
}

impl Grid {
    pub(super) fn new(
        store: LutStore,
        shape: Vec<usize>,
        outputs: usize,
        tetrahedral: bool,
    ) -> Result<Self, CmsError> {
        let values = shape
            .iter()
            .try_fold(outputs, |n, width| n.checked_mul(*width));
        if !(1..=3).contains(&shape.len())
            || shape.iter().any(|&width| width < 2)
            || values != Some(table_len(&store))
        {
            return Err(err("invalid ICC interpolation grid"));
        }
        Ok(Self {
            store,
            shape,
            outputs,
            tetrahedral,
        })
    }

    pub(super) fn lookup(&self, input: [f32; 3]) -> [f32; 3] {
        let dims = self.shape.len();
        let (mut base, mut stride) = (0, self.outputs);
        let mut fraction = [0.0; 3];
        let mut step = [0; 3];
        for i in (0..dims).rev() {
            let (low, weight) = coordinate(input[i], self.shape[i]);
            base += low * stride;
            step[i] = stride;
            fraction[i] = weight;
            stride *= self.shape[i];
        }
        let mut output = [0.0; 3];
        let mut sum = |index, weight: f32| {
            for (offset, dest) in output[..self.outputs].iter_mut().enumerate() {
                *dest += weight * atom(&self.store, index + offset);
            }
        };
        if self.tetrahedral && dims == 3 {
            let mut axis = [0, 1, 2];
            axis.sort_by(|&i, &j| fraction[j].total_cmp(&fraction[i]));
            let mut prev = 1.0;
            let mut corner = base;
            for i in axis {
                sum(corner, prev - fraction[i]);
                corner += step[i];
                prev = fraction[i];
            }
            sum(corner, prev);
        } else {
            for corner in 0..(1 << dims) {
                let (mut offset, mut weight) = (base, 1.0);
                for i in 0..dims {
                    if corner & (1 << i) == 0 {
                        weight *= 1.0 - fraction[i];
                    } else {
                        offset += step[i];
                        weight *= fraction[i];
                    }
                }
                sum(offset, weight);
            }
        }
        output
    }
}

pub(super) struct Lut {
    stages: Vec<Stage>,
    lab: bool,
    legacy_lab: bool,
}

impl Lut {
    pub(super) fn new(
        payload: &LutWarehouse,
        pcs: DataColorSpace,
        forward: bool,
        channels: usize,
    ) -> Result<Self, CmsError> {
        let mut stages = Vec::new();
        let (inputs, outputs) = if forward {
            (channels, 3)
        } else {
            (3, channels)
        };
        let lab = match pcs {
            DataColorSpace::Lab => true,
            DataColorSpace::Xyz => false,
            _ => return Err(err("unsupported ICC connection space")),
        };
        let curve_stage = |curves: &[ToneReprCurve], count| -> Result<Option<Stage>, CmsError> {
            if curves.is_empty() {
                return Ok(None);
            }
            if curves.len() != count {
                return Err(err("ICC curve channel count mismatch"));
            }
            let evaluators = curves
                .iter()
                .map(ToneReprCurve::make_linear_evaluator)
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(Stage::Curves(evaluators)))
        };
        let tables =
            |table: &LutStore, channels: usize, entries: usize| -> Result<Stage, CmsError> {
                if entries < 2 || table_len(table) != entries * channels {
                    return Err(err("invalid ICC lookup table"));
                }
                Ok(Stage::Tables(table.clone(), channels, entries))
            };
        let legacy_lab = match payload {
            LutWarehouse::Lut(data) => {
                if data.num_input_channels as usize != inputs
                    || data.num_output_channels as usize != outputs
                {
                    return Err(err("ICC LUT channel mismatch"));
                }
                if inputs == 3 {
                    stages.push(Stage::Matrix(data.matrix, [0.0; 3]));
                }
                stages.push(tables(
                    &data.input_table,
                    inputs,
                    usize::from(data.num_input_table_entries),
                )?);
                let grid = vec![usize::from(data.num_clut_grid_points); inputs];
                stages.push(Stage::Grid(Grid::new(
                    data.clut_table.clone(),
                    grid,
                    outputs,
                    !lab || forward,
                )?));
                stages.push(tables(
                    &data.output_table,
                    outputs,
                    usize::from(data.num_output_table_entries),
                )?);
                data.lut_type == LutType::Lut16
            }
            LutWarehouse::Multidimensional(data) => {
                if data.num_input_channels as usize != inputs
                    || data.num_output_channels as usize != outputs
                {
                    return Err(err("ICC multidimensional LUT channel mismatch"));
                }
                let stages_a = curve_stage(&data.a_curves, if forward { inputs } else { outputs })?;
                let stages_b = curve_stage(&data.b_curves, if forward { outputs } else { inputs })?;
                let stages_m = curve_stage(&data.m_curves, 3)?;
                let grid = data
                    .clut
                    .as_ref()
                    .map(|store| {
                        let shape = data.grid_points[..inputs]
                            .iter()
                            .map(|&p| usize::from(p))
                            .collect();
                        Grid::new(store.clone(), shape, outputs, !lab || forward).map(Stage::Grid)
                    })
                    .transpose()?;
                let matrix = Stage::Matrix(data.matrix, data.bias.v);
                if forward {
                    stages.extend(stages_a);
                    stages.extend(grid);
                    stages.extend(stages_m);
                    stages.push(matrix);
                    stages.extend(stages_b);
                } else {
                    stages.extend(stages_b);
                    stages.push(matrix);
                    stages.extend(stages_m);
                    stages.extend(grid);
                    stages.extend(stages_a);
                }
                false
            }
        };
        Ok(Self {
            stages,
            lab,
            legacy_lab,
        })
    }

    fn eval(&self, mut value: [f32; 3]) -> [f32; 3] {
        for stage in &self.stages {
            match stage {
                Stage::Matrix(m, bias) => {
                    let out = m.mul_vector(Vector3 {
                        v: value.map(f64::from),
                    });
                    value = std::array::from_fn(|i| (out.v[i] + bias[i]) as f32);
                }
                Stage::Curves(curves) => {
                    for (v, curve) in value.iter_mut().zip(curves) {
                        *v = curve.evaluate_value(*v);
                    }
                }
                Stage::Tables(table, channels, size) => {
                    for (i, v) in value[..*channels].iter_mut().enumerate() {
                        let (off, weight) = coordinate(*v, *size);
                        let index = i * size + off;
                        let a = atom(table, index);
                        *v = a + (atom(table, index + 1) - a) * weight;
                    }
                }
                Stage::Grid(grid) => value = grid.lookup(value),
            }
        }
        value
    }

    pub(super) fn has_grid(&self) -> bool {
        self.stages
            .iter()
            .any(|stage| matches!(stage, Stage::Grid(_)))
    }

    pub(super) fn black(&self) -> f64 {
        let sample = self.eval([0.0; 3]);
        if self.lab {
            let l = f64::from(sample[0])
                * 100.0
                * if self.legacy_lab {
                    65535.0 / 65280.0
                } else {
                    1.0
                };
            return if l > 8.0 {
                ((l + 16.0) / 116.0).powi(3)
            } else {
                l * 27.0 / 24389.0
            };
        }
        f64::from(sample[1]) * (65535.0 / 32768.0)
    }

    pub(super) fn device_samples(&self, xyz: [f64; 3]) -> [f32; 3] {
        let encoded = if self.lab {
            let scaled: [f64; 3] = std::array::from_fn(|i| {
                let pct = (xyz[i] / D50[i]).max(0.0);
                if pct > (6.0_f64 / 29.0).powi(3) {
                    pct.cbrt()
                } else {
                    pct * (841.0 / 108.0) + (4.0 / 29.0)
                }
            });
            let [x, y, z] = scaled;
            let range = if self.legacy_lab {
                65280.0 / 65535.0
            } else {
                1.0
            };
            [
                ((116.0 * y - 16.0) / 100.0) * range,
                ((500.0 * (x - y) + 128.0) / 255.0) * range,
                ((200.0 * (y - z) + 128.0) / 255.0) * range,
            ]
        } else {
            xyz.map(|v| v * (32768.0 / 65535.0))
        };
        self.eval(encoded.map(|v| v.clamp(0.0, 1.0) as f32))
    }
}
