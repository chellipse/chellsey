/* A header name is only recognised on the same line as `# include` or
   `# embed` (N3220 6.4.7p1); after a null directive (6.10.7), `include < a > b`
   on the next line is an ordinary expression. */
int main(void) {
    int include = 1, a = 2, b = 0;
#
    include < a > b;
    return 0;
}
