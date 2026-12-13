/* Case labels are converted to the promoted controlling type (6.8.4.2):
   narrow controlling types promote (so case -1 never matches an
   unsigned char 255, and case 65535 never matches a short -1), while wider
   case constants convert by truncation to the controlling type. Each
   switch returns a distinct wrong code if its conversion goes the other
   way; matching returns 0 overall through the final verdict. */
int pick_uchar(int v) {
    switch ((unsigned char)v) {
        case -1: return 1;   /* promoted type is int: -1 never matches */
        case 255: return 2;
        default: return 3;
    }
}
int pick_short(int v) {
    switch ((short)v) {
        case 65535: return 1;  /* promoted int: 65535 never matches */
        case -1: return 2;
        default: return 3;
    }
}
int pick_uint(unsigned v) {
    switch (v) {
        case -1: return 2;     /* converted to unsigned: UINT_MAX */
        default: return 3;
    }
}
int pick_long(long v) {
    switch (v) {
        case 4294967295u: return 1;  /* converted to long: +4294967295 */
        case -1L: return 2;
        default: return 3;
    }
}
int main(void) {
    if (pick_uchar(255) != 2) return 1;
    if (pick_uchar(511) != 2) return 2; /* 511 truncates to (unsigned char)255 */
    if (pick_short(65535) != 2) return 3;
    if (pick_uint(-1u) != 2) return 4;
    if (pick_long(-1L) != 2) return 5;
    if (pick_long(4294967295L) != 1) return 6;
    return 0;
}
