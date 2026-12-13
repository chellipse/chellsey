// A lone carriage return ends a line, as in gcc: the #if below must
// select the 42 branch. The code lines after this comment are separated
// by CR only (no LF), so keep editors from normalising this file.
#if 1int main(void) { return 42; }#elseint main(void) { return 0; }#endif