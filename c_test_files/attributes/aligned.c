/* `__attribute__((aligned))`, `__attribute__((aligned(N)))`, and
   `[[gnu::aligned(N)]]` on structs/unions, members, typedefs, globals,
   and locals, including runtime alignment checks and `_Alignof`/`sizeof`/
   `offsetof` matching gcc. */
#include <stddef.h>
#include <stdint.h>

/* Struct and union definitions: leading, trailing after `}`, bare = 16. */
struct __attribute__((aligned(16))) SLead {
    char c;
};

struct STrail {
    char c;
} __attribute__((aligned(32)));

struct SBare {
    char c;
} __attribute__((__aligned__));

struct [[gnu::aligned(64)]] SC23 {
    int x;
};

union UAligned {
    char c;
    int i;
} __attribute__((aligned(32)));

/* Struct definitions never lower alignment without `packed`. */
struct SLow {
    int x;
} __attribute__((aligned(2)));

/* Members: leading, trailing, C23 syntax, bit-field, and lower ignored. */
struct SMember {
    char a;
    int b __attribute__((aligned(16)));
    char c;
    __attribute__((aligned(32))) short d;
    char e;
    [[gnu::aligned(16)]] char f;
};

struct SMemberLow {
    char pre;
    int x __attribute__((aligned(2)));
};

struct SBitfield {
    char c;
    int a : 3 __attribute__((aligned(8)));
    char d;
};

/* Typedefs: trailing after `}` raises the struct; trailing after the name
   raises only the typedef (preserving sizeof), as glibc <pthread.h> does. */
typedef struct {
    char c;
} __attribute__((aligned(16))) TdStruct;

typedef struct {
    char c;
} TdAfterName __attribute__((__aligned__));

typedef int AlInt __attribute__((aligned(16)));
typedef int LowInt __attribute__((aligned(2)));

struct HasLowTypedef {
    char c;
    LowInt x;
};

struct HasAlInt {
    char c;
    AlInt x;
};

/* Bare aligned on a typedef overrides even a higher-aligned struct. */
typedef struct STrail TdBareOverride __attribute__((aligned));

/* Globals and statics. */
int g_aligned __attribute__((aligned(64))) = 7;
static int s_aligned __attribute__((aligned(128))) = 11;
[[gnu::aligned(32)]] int g_c23 = 13;
_Alignas(32) int g_both __attribute__((aligned(16))) = 17;
extern int g_redecl __attribute__((aligned(32)));
int g_redecl = 19;
AlInt g_td = 23;
TdAfterName g_td_struct = { 29 };

/* Struct with trailing attribute applied to both the struct and variable. */
struct STrailVar {
    char c;
} __attribute__((aligned(32))) g_svar = { 31 };

static int check_ptr(const void *p, size_t align)
{
    return ((uintptr_t)p & (align - 1)) == 0;
}

int main(void)
{
    int fails = 0;

    /* Struct/union sizes and alignments. */
    if (sizeof(struct SLead) != 16 || _Alignof(struct SLead) != 16) fails += 1;
    if (sizeof(struct STrail) != 32 || _Alignof(struct STrail) != 32) fails += 1;
    if (sizeof(struct SBare) != 16 || _Alignof(struct SBare) != 16) fails += 1;
    if (sizeof(struct SC23) != 64 || _Alignof(struct SC23) != 64) fails += 1;
    if (sizeof(union UAligned) != 32 || _Alignof(union UAligned) != 32) fails += 1;
    if (sizeof(struct SLow) != 4 || _Alignof(struct SLow) != 4) fails += 1;

    /* Members. */
    if (sizeof(struct SMember) != 64 || _Alignof(struct SMember) != 32) fails += 1;
    if (offsetof(struct SMember, b) != 16) fails += 1;
    if (offsetof(struct SMember, c) != 20) fails += 1;
    if (offsetof(struct SMember, d) != 32) fails += 1;
    if (offsetof(struct SMember, f) != 48) fails += 1;
    if (sizeof(struct SMemberLow) != 8 || _Alignof(struct SMemberLow) != 4) fails += 1;
    if (offsetof(struct SMemberLow, x) != 4) fails += 1;
    if (sizeof(struct SBitfield) != 16 || _Alignof(struct SBitfield) != 8) fails += 1;
    if (offsetof(struct SBitfield, d) != 9) fails += 1;

    /* Typedefs. */
    if (sizeof(TdStruct) != 16 || _Alignof(TdStruct) != 16) fails += 1;
    if (sizeof(TdAfterName) != 1 || _Alignof(TdAfterName) != 16) fails += 1;
    if (sizeof(AlInt) != 4 || _Alignof(AlInt) != 16) fails += 1;
    if (sizeof(LowInt) != 4 || _Alignof(LowInt) != 2) fails += 1;
    if (sizeof(struct HasLowTypedef) != 6 || _Alignof(struct HasLowTypedef) != 2) fails += 1;
    if (offsetof(struct HasLowTypedef, x) != 2) fails += 1;
    if (sizeof(struct HasAlInt) != 32 || _Alignof(struct HasAlInt) != 16) fails += 1;
    if (offsetof(struct HasAlInt, x) != 16) fails += 1;
    if (sizeof(TdBareOverride) != 32 || _Alignof(TdBareOverride) != 16) fails += 1;
    if (sizeof(struct STrailVar) != 32 || _Alignof(struct STrailVar) != 32) fails += 1;

    /* Runtime alignment and values of globals/statics. */
    if (!check_ptr(&g_aligned, 64) || g_aligned != 7) fails += 1;
    if (!check_ptr(&s_aligned, 128) || s_aligned != 11) fails += 1;
    if (!check_ptr(&g_c23, 32) || g_c23 != 13) fails += 1;
    if (!check_ptr(&g_both, 32) || g_both != 17) fails += 1;
    if (!check_ptr(&g_redecl, 32) || g_redecl != 19) fails += 1;
    if (!check_ptr(&g_td, 16) || g_td != 23) fails += 1;
    if (!check_ptr(&g_td_struct, 16) || g_td_struct.c != 29) fails += 1;
    if (!check_ptr(&g_svar, 32) || g_svar.c != 31) fails += 1;

    /* Block-scope static and locals (scalar, array, struct, typedef, C23). */
    static int blk_static __attribute__((aligned(64))) = 41;
    int loc_64 __attribute__((aligned(64))) = 43;
    __attribute__((aligned(128))) char loc_arr[5] = { 1, 2, 3, 4, 5 };
    [[gnu::aligned(256)]] long loc_c23 = 47;
    AlInt loc_td = 53;
    struct STrail loc_s = { 59 };
    int loc_bare __attribute__((aligned)) = 61;
    int loc_page __attribute__((aligned(4096))) = 67;

    if (!check_ptr(&blk_static, 64) || blk_static != 41) fails += 1;
    if (!check_ptr(&loc_64, 64) || loc_64 != 43) fails += 1;
    if (!check_ptr(loc_arr, 128) || loc_arr[4] != 5) fails += 1;
    if (!check_ptr(&loc_c23, 256) || loc_c23 != 47) fails += 1;
    if (!check_ptr(&loc_td, 16) || loc_td != 53) fails += 1;
    if (!check_ptr(&loc_s, 32) || loc_s.c != 59) fails += 1;
    if (!check_ptr(&loc_bare, 16) || loc_bare != 61) fails += 1;
    if (!check_ptr(&loc_page, 4096) || loc_page != 67) fails += 1;

    /* Pointer alignment attribute applies to the pointer, not the pointee. */
    int plain = 71;
    int __attribute__((aligned(32))) *ptr = &plain;
    if (!check_ptr(&ptr, 32) || *ptr != 71) fails += 1;

    return fails;
}
