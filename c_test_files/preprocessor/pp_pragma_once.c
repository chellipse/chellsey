// `#pragma once` suppresses later inclusions of the same file, keyed on
// the file's identity rather than its spelling: the second inclusion
// below spells the header `./pp_pragma_once.h`, so this returns 21, not 42.
int main(void) {
    int x = 0;
#include "pp_pragma_once.h"
#include "./pp_pragma_once.h"
    return x;
}
