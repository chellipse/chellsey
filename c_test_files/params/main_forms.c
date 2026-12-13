// `main` may spell its parameters as `char *argv[]` (adjusted to `char **`)
// and qualify them at top level without breaking N3220 5.1.2.3.2.
int main(const int argc, char *const argv[]) {
    return (argc - 1) + (argv[argc] != 0);
}
