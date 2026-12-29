// Exceptions between a program and a library of its own, and going on properly after them.
extern "C" int printf(const char *, ...);
extern "C" void thrower(int);
extern "C" void call_back(void (*)(int), int);
static void local(int n) { throw n; }
__attribute__((noinline)) static int once(int n) {
  try { thrower(n); } catch (int v) { return v + n; }
  return -1;
}
__attribute__((noinline)) static int through(int n) {
  try { call_back(local, n); } catch (int v) { return v * 2; }
  return -1;
}
__attribute__((noinline)) static int deeper(int n) { return n == 0 ? once(3) + through(5) : deeper(n - 1) + 1; }
extern "C" int main() {
  int sum = 0;
  for (int i = 0; i < 200; i++) sum += once(i % 7) + through(i) + deeper(i % 11);
  printf("%d\n", sum);
  return 0;
}
