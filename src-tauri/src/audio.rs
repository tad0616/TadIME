use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::sync::{Arc, Mutex};

pub const RATE: u32 = 16_000;

/// 錄音中的麥克風。drop 之後就停止收音。
pub struct Recorder {
    _stream: cpal::Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    rate: u32,
}

impl Recorder {
    pub fn start() -> Result<Self, String> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or("找不到麥克風")?;
        let config = device
            .default_input_config()
            .map_err(|e| format!("無法使用麥克風：{e}"))?;
        let samples = Arc::new(Mutex::new(Vec::new()));
        let stream = match config.sample_format() {
            SampleFormat::F32 => open::<f32>(&device, &config, &samples),
            SampleFormat::I16 => open::<i16>(&device, &config, &samples),
            SampleFormat::I32 => open::<i32>(&device, &config, &samples),
            SampleFormat::U8 => open::<u8>(&device, &config, &samples),
            other => return Err(format!("不支援的麥克風格式：{other}")),
        }
        .map_err(|e| format!("無法開啟麥克風，請檢查 Windows 的麥克風權限（{e}）"))?;
        stream.play().map_err(|e| format!("無法開始錄音：{e}"))?;
        Ok(Self { _stream: stream, samples, rate: config.sample_rate().0 })
    }

    /// 最近 60 毫秒的音量，換算成 0–1 給畫面用。
    pub fn level(&self) -> f32 {
        let s = self.samples.lock().unwrap();
        let n = (self.rate as usize * 60 / 1000).min(s.len());
        (rms(&s[s.len() - n..]).sqrt() * 2.5).min(1.0)
    }

    pub fn finish(self) -> Vec<f32> {
        let raw = std::mem::take(&mut *self.samples.lock().unwrap());
        downsample(&raw, self.rate)
    }
}

fn open<T>(
    device: &cpal::Device,
    config: &cpal::SupportedStreamConfig,
    samples: &Arc<Mutex<Vec<f32>>>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels() as usize;
    let out = samples.clone();
    device.build_input_stream(
        &config.config(),
        move |data: &[T], _: &_| {
            let mut out = out.lock().unwrap();
            out.extend(
                data.chunks_exact(channels)
                    .map(|f| f.iter().map(|&s| f32::from_sample(s)).sum::<f32>() / channels as f32),
            );
        },
        |e| eprintln!("錄音中斷：{e}"),
        None,
    )
}

fn rms(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
}

/// 降到 16 kHz：每個輸出點取對應區間的平均，順便壓掉高頻。
fn downsample(input: &[f32], rate: u32) -> Vec<f32> {
    if rate <= RATE {
        // 藍牙耳機可能只有 8 kHz，直接重複取樣
        let n = input.len() as u64 * RATE as u64 / rate as u64;
        return (0..n).map(|i| input[(i * rate as u64 / RATE as u64) as usize]).collect();
    }
    let n = input.len() as u64 * RATE as u64 / rate as u64;
    (0..n)
        .map(|i| {
            let a = (i * rate as u64 / RATE as u64) as usize;
            let b = (((i + 1) * rate as u64 / RATE as u64) as usize).min(input.len());
            input[a..b].iter().sum::<f32>() / (b - a) as f32
        })
        .collect()
}

/// 太短或幾乎沒聲音就不送出，避免模型對著雜音編句子。
pub fn has_speech(samples: &[f32]) -> bool {
    samples.len() > RATE as usize * 3 / 10
        && samples.chunks(RATE as usize / 20).any(|w| rms(w) > 0.002)
}

pub fn to_wav(samples: &[f32]) -> Vec<u8> {
    let len = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + len as usize);
    w.extend(b"RIFF");
    w.extend((36 + len).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes()); // PCM
    w.extend(1u16.to_le_bytes()); // 單聲道
    w.extend(RATE.to_le_bytes());
    w.extend((RATE * 2).to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(len.to_le_bytes());
    for s in samples {
        w.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, secs: f32, amp: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize)
            .map(|i| (i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * amp)
            .collect()
    }

    #[test]
    fn resamples_common_rates_without_losing_level() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let out = downsample(&tone(rate, 1.0, 0.5), rate);
            assert!((out.len() as i32 - 16_000).abs() <= 1, "{rate}: {}", out.len());
            assert!((rms(&out) - 0.3535).abs() < 0.01, "{rate}: {}", rms(&out));
        }
    }

    #[test]
    fn skips_silence_and_accidental_taps() {
        assert!(!has_speech(&vec![0.0005; 32_000]));
        assert!(!has_speech(&tone(16_000, 0.1, 0.5)));
        assert!(has_speech(&tone(16_000, 1.0, 0.02)));
    }

    #[test]
    fn wav_header_matches_data() {
        let w = to_wav(&[0.0, 1.0, -1.0]);
        assert_eq!(w.len(), 50);
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 6);
    }
}
