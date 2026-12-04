class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.8/svnui-1.0.8-x86_64-apple-darwin.tar.gz"
  sha256 "0ae1e8751be01107f77192a7cf44570b2eceb795acbb68e6b45943fe96230b7f"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.8/svnui-1.0.8-aarch64-apple-darwin.tar.gz"
      sha256 "41b29fa4a9d5f1e38c79b67e2e04bbdc29ada2c11b0972d4a28640bbf4295a12"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.8", shell_output("#{bin}/svnui --version")
  end
end
