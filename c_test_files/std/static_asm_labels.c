// A block-scope `static` with an asm label links under that label (the
// file-scope objects below claim the dotted neighbours), while one without
// a label gets an invented symbol of its own. A string literal likewise
// keeps its invented name clear of the `.Lstr.0` label claimed here.
int first __asm__("counter.0") = 4;
int second __asm__("_counter.0") = 5;
char tag[] __asm__(".Lstr.0") = "ab";

int bump(void) {
    static int counter __asm__("counter") = 3;
    return counter++;
}

int bump_plain(void) {
    static int plain = 10;
    return plain++;
}

const char *text(void) {
    return "ab";
}

int main(void) {
    if (bump() != 3) return 1;
    if (bump() != 4) return 2;
    if (first != 4 || second != 5) return 3;
    if (bump_plain() != 10) return 4;
    if (bump_plain() != 11) return 5;
    if (tag[0] != 'a' || tag[1] != 'b') return 6;
    if (text()[0] != 'a' || text()[1] != 'b') return 7;
    return 0;
}
