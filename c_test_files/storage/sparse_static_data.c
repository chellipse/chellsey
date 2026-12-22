/* Small counterparts of large mostly-zero globals: read-only zero array
   (`.rodata`), short string with a long zero tail (`.data`), sparse
   interior zero runs, and a sparse pointer array with relocations. */
const int ro_zero[256];
char tail_str[2][512] = { "1234", };
int sparse_ints[128] = { [0] = 7, [64] = 19, [127] = 42 };
const int *sparse_ptrs[64] = { [0] = &ro_zero[0], [32] = &ro_zero[128] };

int main(void) {
    for (int i = 0; i < 256; i++) {
        if (ro_zero[i] != 0) return 1;
    }
    if (tail_str[0][0] != '1' || tail_str[0][1] != '2'
        || tail_str[0][2] != '3' || tail_str[0][3] != '4') {
        return 2;
    }
    for (int i = 4; i < 512; i++) {
        if (tail_str[0][i] != 0) return 3;
    }
    for (int i = 0; i < 512; i++) {
        if (tail_str[1][i] != 0) return 4;
    }
    for (int i = 0; i < 128; i++) {
        int want = (i == 0) ? 7 : (i == 64) ? 19 : (i == 127) ? 42 : 0;
        if (sparse_ints[i] != want) return 5;
    }
    if (sparse_ptrs[0] != &ro_zero[0] || sparse_ptrs[32] != &ro_zero[128]) {
        return 6;
    }
    for (int i = 0; i < 64; i++) {
        if (i != 0 && i != 32 && sparse_ptrs[i] != 0) return 7;
    }
    return 0;
}
