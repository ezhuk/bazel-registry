#include <folly/folly-config.h>

#include <iostream>

int main() {
  std::cout << "FOLLY_HAVE_PTHREAD=" << FOLLY_HAVE_PTHREAD << '\n';
  return 0;
}
