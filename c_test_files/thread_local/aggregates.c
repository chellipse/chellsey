// Arrays, structs, unions, alignment, and by-value aggregate passing for
// _Thread_local objects.

struct Inner {
    char tag;
    long val;
};

struct Pair {
    int a;
    double b;
    struct Inner in;
};

union Word {
    int i;
    unsigned char bytes[4];
};

_Thread_local int tl_arr[] = {10, 20, 30, 40, 50};
_Thread_local int tl_zero_arr[6];
_Thread_local char tl_msg[] = "hello";
_Thread_local struct Pair tl_pair = { .a = 7, .b = 2.5, .in = { .tag = 'Z', .val = 999L } };
_Thread_local struct Pair tl_zero_pair;
_Thread_local union Word tl_word = { .i = 0x01020304 };

// Over-aligned struct member checks alignment propagation into .tdata/.tbss.
struct Aligned {
    _Alignas(64) long x;
};
_Thread_local char pad_tdata = 1;
_Thread_local struct Aligned tl_aligned_init = { 77 };
_Thread_local char pad_tbss;
_Thread_local struct Aligned tl_aligned_zero;

static struct Pair double_pair(struct Pair p) {
    p.a *= 2;
    p.b *= 2.0;
    p.in.val += 1;
    return p;
}

int main(void) {
    // Array of 5 ints = 20 bytes >= 16: psABI aligns to 16 bytes.
    if (((unsigned long)&tl_arr & 15UL) != 0) return 1;
    if (((unsigned long)&tl_zero_arr & 15UL) != 0) return 2;
    if (((unsigned long)&tl_aligned_init & 63UL) != 0) return 3;
    if (((unsigned long)&tl_aligned_zero & 63UL) != 0) return 4;

    if (sizeof(tl_arr) != 5 * sizeof(int)) return 5;
    if (sizeof(tl_msg) != 6) return 6;
    if (tl_msg[0] != 'h' || tl_msg[4] != 'o' || tl_msg[5] != '\0') return 7;

    int sum = 0;
    for (int i = 0; i < 5; i++) {
        sum += tl_arr[i];
        tl_zero_arr[i] = tl_arr[i] + i;
    }
    if (sum != 150) return 8;
    if (tl_zero_arr[4] != 54 || tl_zero_arr[5] != 0) return 9;

    if (tl_pair.a != 7 || tl_pair.b != 2.5 || tl_pair.in.tag != 'Z' || tl_pair.in.val != 999L)
        return 10;
    if (tl_zero_pair.a != 0 || tl_zero_pair.b != 0.0 || tl_zero_pair.in.val != 0L)
        return 11;

    tl_zero_pair = double_pair(tl_pair);
    if (tl_zero_pair.a != 14 || tl_zero_pair.b != 5.0 || tl_zero_pair.in.val != 1000L)
        return 12;

    if (tl_word.bytes[0] != 0x04 || tl_word.bytes[3] != 0x01) return 13;
    if (tl_aligned_init.x != 77 || tl_aligned_zero.x != 0) return 14;
    tl_aligned_zero.x = 88;
    if (tl_aligned_zero.x != 88) return 15;
    return 0;
}
