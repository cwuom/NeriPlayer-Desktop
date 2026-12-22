#define main neri_lyricalign_tests_main
#include "neri_lyricalign_test.cpp"
#undef main

extern "C" int neri_neural_run_lyricalign_tests() { return neri_lyricalign_tests_main(); }
