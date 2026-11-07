class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/0.9.0/svnui-0.9.0-x86_64-apple-darwin.tar.gz"
  sha256 "5b988bf0ac394b46f04a47b5f02d64074126e84368f791234882ceb817388e83"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/0.9.0/svnui-0.9.0-aarch64-apple-darwin.tar.gz"
      sha256 "cd41e4eb81274ba8f6b03fd723815bf8f4d850c48eb7aa4a65abd625a1aaa2f7"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "0.9.0", shell_output("#{bin}/svnui --version")
  end
end
