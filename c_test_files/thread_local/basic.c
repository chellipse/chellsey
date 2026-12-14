// File-scope and block-scope _Thread_local declarations, linkage, tentative
// definitions, redeclarations, shadowing, and const qualification.

_Thread_local int tl_init = 42;
_Thread_local int tl_zero;
_Thread_local int tl_explicit_zero = 0;

static _Thread_local int tl_stat_init = 7;
static _Thread_local int tl_stat_zero;
_Thread_local static int tl_order_stat = 13;

// Extern redeclarations before and after definition.
extern _Thread_local int tl_tent;
_Thread_local extern int tl_tent;
_Thread_local int tl_tent = 99;

static _Thread_local int tl_stat_tent = 55;
extern _Thread_local int tl_stat_tent;

const _Thread_local int tl_const_init = 123;
const _Thread_local int tl_const_zero;

int plain_global = 5;

static int bump_block_static(int step) {
    static _Thread_local int acc = 10;
    static _Thread_local int zero_acc;
    _Thread_local static int rev = 1;
    acc += step;
    zero_acc += step * 2;
    rev += 1;
    return acc + zero_acc + rev;
}

static int shadow_test(void) {
    int sum = 0;
    {
        // Block-scope extern refers to file-scope _Thread_local.
        extern _Thread_local int tl_init;
        _Thread_local extern int tl_stat_tent;
        sum += tl_init + tl_stat_tent;
    }
    {
        // Block-scope static _Thread_local shadows file-scope non-TLS global.
        static _Thread_local int plain_global = 77;
        sum += plain_global;
    }
    {
        // Plain local shadows file-scope _Thread_local.
        int tl_init = 3;
        sum += tl_init;
    }
    sum += plain_global;
    return sum;
}

int main(void) {
    if (tl_init != 42) return 1;
    if (tl_zero != 0) return 2;
    if (tl_explicit_zero != 0) return 3;
    if (tl_stat_init != 7) return 4;
    if (tl_stat_zero != 0) return 5;
    if (tl_order_stat != 13) return 6;
    if (tl_tent != 99) return 7;
    if (tl_stat_tent != 55) return 8;
    if (tl_const_init != 123) return 9;
    if (tl_const_zero != 0) return 10;

    tl_zero = 100;
    tl_stat_zero = -4;
    if (tl_zero != 100 || tl_stat_zero != -4) return 11;

    // First call: acc=11, zero_acc=2, rev=2 -> 15
    if (bump_block_static(1) != 15) return 12;
    // Second call: acc=14, zero_acc=8, rev=3 -> 25
    if (bump_block_static(3) != 25) return 13;

    // 42 + 55 + 77 + 3 + 5 = 182
    if (shadow_test() != 182) return 14;
    return 0;
}
