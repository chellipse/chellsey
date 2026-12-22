/* Initializers over arrays and unions whose byte size fits in `PTRDIFF_MAX`
   (2^63 - 1) but exceeds `u64::MAX / 8` (2^61 - 1) must not overflow when
   converting byte offsets and sizes to bit ranges. Each compound literal here
   is an unevaluated `sizeof` operand in its own function so no huge object is
   materialized and gcc's per-function local-size cap is not exceeded. */

static int below_u64_bit_limit(void) {
    return sizeof((int[576460752303423487ULL]){ 1 }) == 2305843009213693948ULL;
}

static int at_u64_bit_limit(void) {
    return sizeof((int[576460752303423488ULL]){ 1 }) == 2305843009213693952ULL;
}

static int bug_a_size(void) {
    return sizeof((int[1729382256910270464ULL]){ 2 }) == 6917529027641081856ULL;
}

static int bug_b_shape(void) {
    return sizeof((int[290402579584647168ULL][3]){ {1, 2, 3}, }) == 3484830955015766016ULL;
}

static int high_designator(void) {
    return sizeof((int[1729382256910270464ULL]){ [1729382256910270463ULL] = 2 })
        == 6917529027641081856ULL;
}

static int high_designator_overwrite(void) {
    return sizeof((int[1729382256910270464ULL]){
               [1000000000000000000ULL] = 2,
               [1000000000000000000ULL] = 3,
           })
        == 6917529027641081856ULL;
}

static int unknown_bound_completion(void) {
    return sizeof((int[]){ [1729382256910270463ULL] = 2 }) == 6917529027641081856ULL;
}

static int union_clear_range(void) {
    return sizeof((union { int a[1729382256910270464ULL]; int b; }){
               .a = { [1729382256910270463ULL] = 2 },
               .b = 1,
           })
        == 6917529027641081856ULL;
}

static int near_ptrdiff_max(void) {
    /* gcc's per-function local-size cap leaves 512 bytes of headroom below PTRDIFF_MAX */
    return sizeof((char[9223372036854774784ULL]){ [9223372036854774783ULL] = 1 })
        == 9223372036854774784ULL;
}

int main(void) {
    if (!below_u64_bit_limit()) return 1;
    if (!at_u64_bit_limit()) return 2;
    if (!bug_a_size()) return 3;
    if (!bug_b_shape()) return 4;
    if (!high_designator()) return 5;
    if (!high_designator_overwrite()) return 6;
    if (!unknown_bound_completion()) return 7;
    if (!union_clear_range()) return 8;
    if (!near_ptrdiff_max()) return 9;
    return 0;
}
