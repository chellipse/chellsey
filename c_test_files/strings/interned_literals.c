/* Identical string literals are one object in a translation unit, as gcc
   merges them (N3220 6.4.5p7 leaves sharing unspecified): their addresses
   compare equal at run time, and the difference of two addresses into
   them folds to a constant in a static initializer. */
int z = (&"Foobar"[1] - &"Foobar"[0]);
int w = (&"aaaa"[3] - &"aaaa"[0]);
const char *same1 = "merged-literal";
const char *same2 = "merged-" "literal";

int main(void) {
    if (z != 1) return 1;
    if (w != 3) return 2;
    if (same1 != same2) return 3;
    if ("merged-literal" != same1) return 4;
    if (&"Foobar"[1] - &"Foobar"[0] != 1) return 5;
    if (same1[0] != 'm' || same2[6] != '-') return 6;
    return 0;
}
