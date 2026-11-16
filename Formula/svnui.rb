class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.0/svnui-1.0.0-x86_64-apple-darwin.tar.gz"
  sha256 "644edeee6e39276db8d6a6ec7468e65a836e2cc9673b3aef94b56b5db425d7a5"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.0/svnui-1.0.0-aarch64-apple-darwin.tar.gz"
      sha256 "ad222d6b247c84091e1507daa5a3779237317b70e366f4fe51fcfd4876de535c"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.0", shell_output("#{bin}/svnui --version")
  end
end
