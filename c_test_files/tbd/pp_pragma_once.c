// #pragma once is ignored: the header is included twice.
// gcc -std=c23: this returns 21 (second inclusion suppressed).
// chellsey: this returns 42 (the header body runs twice).
// _Pragma / #pragma once is a widely supported implementation pragma
// (N3220 6.10.9.1 leaves _Pragma semantics to the implementation;
// gcc implements "once").
int main(void) {
    int x = 0;
#include "pp_pragma_once.h"
#include "pp_pragma_once.h"
    return x;
}
