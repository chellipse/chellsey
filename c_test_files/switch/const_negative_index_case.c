/* Regression (fuzz seeds 1150 and 2322): this valid, UB-free program made
   the -O2 backend panic with "attempt to add with overflow" in select.rs.
   The switch discriminant is unknown at compile time (read through a
   volatile), so case 0's body is selected as reachable code even though
   at runtime the discriminant is 249 and case 0 never executes. The -O2
   optimizer nevertheless computed the address arr0[i1] with the constant
   index -2^30 while selecting code for the case body. -O0 compiled and
   ran it correctly. Same panic site as the INT_MIN-indexed case. */
static volatile int opaque_zero = 0;

int main(void)
{
    int i1 = -0x40000000;
    short arr0[5];
    unsigned ui0 = 249 ^ opaque_zero;
    switch (ui0) {
        case 0: {
            arr0[i1] = 0;
        }
        default: {
            break;
        }
    }
    return 0; /* case 0 not taken */
}
