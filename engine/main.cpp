// TadIME 本機語音辨識引擎：用 whisper.cpp 跑 Breeze ASR 25。
//
// 由 TadIME 啟動，只透過標準輸入輸出溝通，不開網路連接埠。
// TadIME 結束時標準輸入會關閉，引擎就跟著結束。
//
//   啟動完成：  "ready\t<裝置名稱>\n"
//   要求：      u32 提示詞位元組數、提示詞（UTF-8）、u32 取樣數、f32 取樣（16 kHz 單聲道）
//   回應：      u32 狀態（0 = 成功）、u32 位元組數、文字（UTF-8，每段一行）
#include "ggml-backend.h"
#include "whisper.h"

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <string>
#include <thread>
#include <vector>

#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

static bool read_exact(void * p, size_t n) { return n == 0 || fread(p, 1, n, stdin) == n; }

static void reply(uint32_t status, const std::string & text) {
    const uint32_t head[2] = { status, (uint32_t) text.size() };
    fwrite(head, 4, 2, stdout);
    fwrite(text.data(), 1, text.size(), stdout);
    fflush(stdout);
}

// 選獨立顯卡；有好幾張時選記憶體最大的。whisper.cpp 預設用第一張，可能會選到內建顯示。
static int pick_gpu(std::string & name) {
    int index = -1, count = 0;
    bool best_discrete = false;
    size_t best_memory = 0;
    for (size_t i = 0; i < ggml_backend_dev_count(); ++i) {
        ggml_backend_dev_t dev = ggml_backend_dev_get(i);
        const auto type = ggml_backend_dev_type(dev);
        if (type != GGML_BACKEND_DEVICE_TYPE_GPU && type != GGML_BACKEND_DEVICE_TYPE_IGPU) continue;
        const bool discrete = type == GGML_BACKEND_DEVICE_TYPE_GPU;
        size_t free = 0, total = 0;
        ggml_backend_dev_memory(dev, &free, &total);
        if (index < 0 || discrete > best_discrete || (discrete == best_discrete && total > best_memory)) {
            index = count;
            best_discrete = discrete;
            best_memory = total;
            name = ggml_backend_dev_description(dev);
        }
        ++count;
    }
    return index;
}

int main(int argc, char ** argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: breeze-engine <model>\n");
        return 2;
    }
#ifdef _WIN32
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    ggml_backend_load_all();

    std::string device = "CPU";
    const int gpu = pick_gpu(device);
    whisper_context_params cp = whisper_context_default_params();
    cp.use_gpu = gpu >= 0;
    cp.gpu_device = std::max(gpu, 0);
    whisper_context * ctx = whisper_init_from_file_with_params(argv[1], cp);
    if (!ctx) return 1;

    auto run = [&](const std::string & prompt, const std::vector<float> & audio) {
        // 有顯卡就用較準的 beam search，只有 CPU 時求快
        whisper_full_params p = whisper_full_default_params(gpu >= 0 ? WHISPER_SAMPLING_BEAM_SEARCH : WHISPER_SAMPLING_GREEDY);
        p.n_threads = std::clamp((int) std::thread::hardware_concurrency() / 2, 1, 8);
        p.language = "zh";
        p.initial_prompt = prompt.empty() ? nullptr : prompt.c_str();
        p.suppress_nst = true;
        p.print_progress = p.print_realtime = p.print_timestamps = p.print_special = false;
        return whisper_full(ctx, p, audio.data(), (int) audio.size());
    };
    // 顯卡第一次執行要先編譯運算程式，先用一秒靜音跑過，之後才不會卡
    if (run("", std::vector<float>(WHISPER_SAMPLE_RATE, 0.0f)) != 0) return 1;

    printf("ready\t%s\n", device.c_str());
    fflush(stdout);

    for (;;) {
        uint32_t n = 0;
        if (!read_exact(&n, 4) || n > 1 << 20) break;
        std::string prompt(n, '\0');
        if (!read_exact(&prompt[0], n) || !read_exact(&n, 4) || n > WHISPER_SAMPLE_RATE * 3600u) break;
        std::vector<float> audio(n);
        if (!read_exact(audio.data(), n * sizeof(float))) break;

        if (run(prompt, audio) != 0) {
            reply(1, "");
            continue;
        }
        std::string text;
        for (int i = 0; i < whisper_full_n_segments(ctx); ++i) {
            const char * segment = whisper_full_get_segment_text(ctx, i);
            // 一個中文字的位元組可能被切在兩段，這時不能在中間換行
            const bool continues = ((unsigned char) segment[0] & 0xC0) == 0x80;
            if (!text.empty() && !continues) text += '\n';
            text += segment;
        }
        reply(0, text);
    }
    whisper_free(ctx);
    return 0;
}
