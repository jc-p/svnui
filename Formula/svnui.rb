class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/0.8.2/svnui-0.8.2-x86_64-apple-darwin.tar.gz"
  sha256 "e3cfc4c7a389b39a1cd62edabf0a981f0b5153bf600a54d270dbf415e27c9893"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/0.8.2/svnui-0.8.2-aarch64-apple-darwin.tar.gz"
      sha256 "003b3519f8b57e2c53d9d5e9df7cb202bdca72bf6047a3d641671e0b76f0d0c5"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "0.8.2", shell_output("#{bin}/svnui --version")
  end
end
