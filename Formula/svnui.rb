class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.6/svnui-1.0.6-x86_64-apple-darwin.tar.gz"
  sha256 "7f25c386a6dfe52fbe7e2dd7893655dd27e18a2f20b7381fbae350b18904c45b"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.6/svnui-1.0.6-aarch64-apple-darwin.tar.gz"
      sha256 "1f56f3481aedd426383085630798bf509353e1a4801812955d52e8537c458326"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.6", shell_output("#{bin}/svnui --version")
  end
end
