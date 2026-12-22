/* Static array objects initialized from array compound literals:
   - unknown-bound arrays take their bound from the compound literal
   - top-level/element qualifiers on the array (const, _Atomic) may differ
   - struct members of array type accept matching-size compound literals */
#include <stdatomic.h>
#include <stdio.h>

int a_unsized_sized[] = (int[2]){1, 2};
int a_unsized_partial[] = (int[4]){10, 20};
int a_unsized_unsized[] = (int[]){3, 4, 5};
static const int a_const_unsized[] = (const int[2]){6, 7};
const int a_const_from_mut[2] = (int[2]){8, 9};
int a_mut_from_const[2] = (const int[2]){11, 12};
const int a_const_unsized_mut[] = (int[2]){13, 14};
const int a_const_2d[2][2] = (int[2][2]){{1, 2}, {3, 4}};
int a_2d_unsized[][2] = (int[3][2]){{5, 6}, {7, 8}};
int a_2d_unsized_u[][2] = (int[][2]){{9, 10}, {11, 12}};
char s_unsized[] = (char[]){"hi"};
char s_unsized_padded[] = (char[5]){"ok"};
char s_sized_exact[3] = (char[]){"ab"};
int a_sized_unsized[2] = (int[]){21, 22};
_Atomic int a_atomic_from_plain[2] = (int[2]){31, 32};

struct Wrap {
    int pad;
    int arr[2];
    const int carr[2];
};

struct Wrap g_wrap = { 99, (int[]){41, 42}, (int[2]){43, 44} };

_Static_assert(sizeof a_unsized_sized == 2 * sizeof(int), "");
_Static_assert(sizeof a_unsized_partial == 4 * sizeof(int), "");
_Static_assert(sizeof a_unsized_unsized == 3 * sizeof(int), "");
_Static_assert(sizeof a_const_unsized == 2 * sizeof(int), "");
_Static_assert(sizeof a_const_unsized_mut == 2 * sizeof(int), "");
_Static_assert(sizeof a_2d_unsized == 6 * sizeof(int), "");
_Static_assert(sizeof a_2d_unsized_u == 4 * sizeof(int), "");
_Static_assert(sizeof s_unsized == 3, "");
_Static_assert(sizeof s_unsized_padded == 5, "");

static int block_static(void) {
    static const unsigned short bs1[] = (const unsigned short[]){55};
    static int bs2[] = (int[3]){61, 62};
    static const int bs3[2] = (int[2]){63, 64};
    _Static_assert(sizeof bs1 == sizeof(unsigned short), "");
    _Static_assert(sizeof bs2 == 3 * sizeof(int), "");
    return bs1[0] + bs2[0] + bs2[1] + bs2[2] + bs3[0] + bs3[1];
}

int main(void) {
    printf("%d %d | %d %d %d %d | %d %d %d | %d %d | %d %d | %d %d | %d %d | %d %d %d %d\n",
           a_unsized_sized[0], a_unsized_sized[1],
           a_unsized_partial[0], a_unsized_partial[1], a_unsized_partial[2], a_unsized_partial[3],
           a_unsized_unsized[0], a_unsized_unsized[1], a_unsized_unsized[2],
           a_const_unsized[0], a_const_unsized[1],
           a_const_from_mut[0], a_const_from_mut[1],
           a_mut_from_const[0], a_mut_from_const[1],
           a_const_unsized_mut[0], a_const_unsized_mut[1],
           a_const_2d[0][0], a_const_2d[0][1], a_const_2d[1][0], a_const_2d[1][1]);
    printf("%d %d %d | %d %d | %s %s %s | %d %d | %d %d | %d %d %d %d %d | %d\n",
           a_2d_unsized[0][0], a_2d_unsized[1][1], a_2d_unsized[2][0],
           a_2d_unsized_u[0][0], a_2d_unsized_u[1][1],
           s_unsized, s_unsized_padded, s_sized_exact,
           a_sized_unsized[0], a_sized_unsized[1],
           atomic_load(&a_atomic_from_plain[0]), atomic_load(&a_atomic_from_plain[1]),
           g_wrap.pad, g_wrap.arr[0], g_wrap.arr[1], g_wrap.carr[0], g_wrap.carr[1],
           block_static());
    return 0;
}
