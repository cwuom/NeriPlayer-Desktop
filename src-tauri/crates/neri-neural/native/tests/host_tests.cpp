// 移动端的原生测试原样搬过来，由 Rust 测试调用
#define main neri_vocalsep_tests_main
#include "neri_vocalsep_test.cpp"
#undef main
#undef CHECK

extern "C" int neri_neural_run_vocalsep_tests() { return neri_vocalsep_tests_main(); }
