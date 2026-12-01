class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.7/svnui-1.0.7-x86_64-apple-darwin.tar.gz"
  sha256 "ce265d7d4f03aeb84919dd6db01245e768259c9614e7b31db48a9c648e2ece92"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.7/svnui-1.0.7-aarch64-apple-darwin.tar.gz"
      sha256 "ef4cb671af0afb606d979b33f2e35b48d468549a2138b5dd0006789e4507c3b2"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.7", shell_output("#{bin}/svnui --version")
  end
end
