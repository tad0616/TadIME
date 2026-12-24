// Ubuntu 24.04 的 mingw-w64 標頭檔還沒有這些定義（Windows 10 1709 起提供）
#pragma once
typedef struct {
    unsigned long Version;
    unsigned long ControlMask;
    unsigned long StateMask;
} THREAD_POWER_THROTTLING_STATE;
#define THREAD_POWER_THROTTLING_CURRENT_VERSION 1
#define THREAD_POWER_THROTTLING_EXECUTION_SPEED 1
