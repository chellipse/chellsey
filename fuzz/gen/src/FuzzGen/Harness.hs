-- | Driving real compilers: the calibration mode (gcc and clang against the
-- interpreter, plus gcc @_Generic@ type probes) and the chellsey mode.
--
-- In calibration every disagreement is a bug in the generator's C model,
-- and every UBSan report is a UB leak past the interpreter. In chellsey
-- mode a disagreement is a candidate chellsey bug, which is minimized and
-- then re-checked against gcc and clang before it is reported.
module FuzzGen.Harness
  ( Toolchain (..)
  , loadToolchain
  , RunOptions (..)
  , Mode (..)
  , defaultChellseyFlags
  , runCampaign
  , generateSeed
  )
where

import Control.Concurrent.Async (replicateConcurrently_)
import Control.Concurrent.MVar
import Control.Exception (SomeException, evaluate, try)
import Control.Monad (forM, forM_, when)
import Data.Char (isDigit, isSpace, toLower)
import Data.IORef
import Data.List (intercalate, isInfixOf, isPrefixOf, isSuffixOf, minimumBy, sortOn)
import Data.Map.Strict (Map)
import Data.Map.Strict qualified as Map
import Data.Maybe (fromMaybe, listToMaybe, mapMaybe)
import Data.Ord (comparing)
import Data.Time.Clock (diffUTCTime, getCurrentTime)
import FuzzGen.CType
import FuzzGen.Expr
import FuzzGen.Gen (GenConfig (..))
import FuzzGen.Interp (UBKind)
import FuzzGen.Literal (parseIntLiteral)
import FuzzGen.Minimize
import FuzzGen.PrettyC
import FuzzGen.Program
import FuzzGen.Repair
import Numeric (readHex)
import System.Directory
import System.Environment (getEnvironment, lookupEnv)
import System.Exit
import System.FilePath
import System.IO
import System.Process

data Toolchain = Toolchain
  { tcRefcc :: FilePath
  , tcRefccFlags :: [String]
  , tcClang :: FilePath
  , tcClangFlags :: [String]
  , tcEnv :: [(String, String)]
  }

-- | gcc comes from the devShell's REFCC/REFCC_FLAGS (unwrapped gcc, as for
-- run.py). clang is the unwrapped REFCLANG/REFCLANG_FLAGS when the shell
-- provides them, else the wrapped clang from PATH with the nixpkgs
-- cc-wrapper's hardening off (its -fwrapv would hide signed overflow from
-- UBSan; the sanitizer canary checks this).
loadToolchain :: IO Toolchain
loadToolchain = do
  refcc <- lookupEnv "REFCC"
  flags <- lookupEnv "REFCC_FLAGS"
  refclang <- lookupEnv "REFCLANG"
  clangFlags <- lookupEnv "REFCLANG_FLAGS"
  case (refcc, flags) of
    (Just cc, Just fl) -> do
      env <- getEnvironment
      let clean = [(k, v) | (k, v) <- env, not ("SAN_OPTIONS" `isSuffixOf` k), k /= "NIX_HARDENING_ENABLE"]
          (clangPath, clangArgs) = case (refclang, clangFlags) of
            (Just c, Just f) -> (c, words f ++ ["-fuse-ld=mold"])
            _ -> ("clang", [])
      pure (Toolchain cc (words fl) clangPath clangArgs (("NIX_HARDENING_ENABLE", "") : clean))
    _ -> die "REFCC/REFCC_FLAGS are unset: run inside `nix develop .#fuzzgen`"

data Mode = Calibrate | Chellsey FilePath [String]
  deriving (Eq, Show)

defaultChellseyFlags :: [String]
defaultChellseyFlags =
  [ "-O0"
  , "-O2"
  , "-O2 --regalloc-stress=spill-all"
  , "--regalloc-stress=restricted3"
  ]

data RunOptions = RunOptions
  { optMode :: Mode
  , optSeed :: Int
  , optCount :: Int
  , optJobs :: Int
  , optOut :: FilePath
  , optKeep :: Bool
  , optClang :: Bool
  , optGccO2 :: Bool
  , optConfig :: GenConfig
  , optMinimizeBudget :: Int
  }

-- Compilers.

data Outcome
  = BuildFailed String
  | Ran ExitCode String String
  | TimedOut
  deriving (Show)

data Compiler = Compiler
  { ccName :: String
  , ccBuild :: FilePath -> FilePath -> IO (Either String ())
  }

runTimed :: Toolchain -> Int -> FilePath -> [String] -> IO (ExitCode, String, String)
runTimed tc secs cmd args =
  withCreateProcess (proc "timeout" (show secs : cmd : args)) {env = Just (tcEnv tc), std_out = CreatePipe, std_err = CreatePipe} $ \_ (Just hout) (Just herr) ph -> do
    -- Compiler diagnostics may contain UTF-8 (gcc's quotes) whatever the
    -- locale encoding is; decoding must not throw.
    hSetEncoding hout utf8
    hSetEncoding herr utf8
    out <- hGetContents hout
    err <- hGetContents herr
    _ <- evaluate (length out)
    _ <- evaluate (length err)
    code <- waitForProcess ph
    pure (code, out, err)

buildWith :: Toolchain -> FilePath -> [String] -> IO (Either String ())
buildWith tc cmd args = do
  (code, out, err) <- runTimed tc 60 cmd args
  pure $ case code of
    ExitSuccess -> Right ()
    ExitFailure 124 -> Left "compiler timed out"
    ExitFailure n -> Left ("exit " ++ show n ++ "\n" ++ out ++ err)

gcc :: Toolchain -> String -> Bool -> Compiler
gcc tc opt ubsan = Compiler name $ \src exe ->
  buildWith tc (tcRefcc tc) $
    tcRefccFlags tc ++ ["-std=c23", "-fuse-ld=mold", opt, "-w"] ++ sanitize ubsan ++ [src, "-o", exe]
  where
    name = "gcc" ++ opt ++ (if ubsan then "-ubsan" else "")

clang :: Toolchain -> String -> Bool -> Compiler
clang tc opt ubsan = Compiler name $ \src exe ->
  -- clang 21 makes the chained-comparison warning (a < b <= c, valid C)
  -- an error by default, which -w does not silence.
  buildWith tc (tcClang tc) $
    tcClangFlags tc
      ++ ["-std=c23", opt, "-fno-wrapv", "-w", "-Wno-error=parentheses"]
      ++ sanitize ubsan
      ++ [src, "-o", exe]
  where
    name = "clang" ++ opt ++ (if ubsan then "-ubsan" else "")

sanitize :: Bool -> [String]
sanitize on = if on then ["-fsanitize=undefined", "-fno-sanitize-recover=all"] else []

-- | chellsey compiles to an object; the reference gcc links it, as run.py does.
chellsey :: Toolchain -> FilePath -> String -> Compiler
chellsey tc cc flags = Compiler name $ \src exe -> do
  let obj = exe <.> "o"
  r <- buildWith tc cc (words flags ++ ["-std=c23", src, "-o", obj])
  case r of
    Left err -> pure (Left err)
    Right () ->
      buildWith tc (tcRefcc tc) $ tcRefccFlags tc ++ ["-fuse-ld=mold", "-z", "noexecstack", obj, "-o", exe]
  where
    name = case flagLabel flags of
      "" -> "chellsey"
      lbl -> "chellsey-" ++ lbl

flagLabel :: String -> String
flagLabel = intercalate "_" . map clean . words
  where
    clean tok =
      let s = dropWhile (== '-') tok
          s' = fromMaybe s (stripPrefix' "regalloc-stress=" s)
       in map (\c -> if c `elem` ("/:=" :: String) then '-' else c) s'
    stripPrefix' p str
      | p `isPrefixOf` str = Just (drop (length p) str)
      | otherwise = Nothing

buildAndRun :: Toolchain -> Compiler -> FilePath -> FilePath -> IO Outcome
buildAndRun tc c src exe = do
  b <- ccBuild c src exe
  case b of
    Left err -> pure (BuildFailed err)
    Right () -> do
      (code, out, err) <- runTimed tc 10 exe []
      pure $ case code of
        ExitFailure 124 -> TimedOut
        _ -> Ran code out err

-- Verdicts.

data Verdict
  = Agrees
  | UBSanReport String
  | WrongOutput Int String
  | Crashed String
  | RejectsValid String
  | Hung
  deriving (Show)

-- | Compare a run against the interpreter's output.
judge :: String -> Outcome -> Verdict
judge expected = \case
  BuildFailed err -> RejectsValid err
  TimedOut -> Hung
  Ran code out err
    | "runtime error:" `isInfixOf` err -> UBSanReport (firstLineWith "runtime error:" err)
    | code /= ExitSuccess -> Crashed (show code ++ "\n" ++ take 2000 err)
    | out /= expected -> WrongOutput (firstDiff (lines expected) (lines out)) out
    | otherwise -> Agrees
  where
    firstLineWith pat s = fromMaybe s (listToMaybe [l | l <- lines s, pat `isInfixOf` l])
    firstDiff a b = length (takeWhile id (zipWith (==) a b))

verdictTag :: Verdict -> String
verdictTag = \case
  Agrees -> "agrees"
  UBSanReport _ -> "ubsan-report"
  WrongOutput _ _ -> "wrong-output"
  Crashed _ -> "crash"
  RejectsValid _ -> "rejects-valid"
  Hung -> "timeout"

-- | Same failure class as the original? For a rejected program, also the
-- same diagnostic text (locations and colors stripped).
sameFailure :: Verdict -> Verdict -> Bool
sameFailure a b = case (a, b) of
  (RejectsValid x, RejectsValid y) -> diagnosticKey x == diagnosticKey y
  _ -> verdictTag a == verdictTag b && verdictTag a /= "agrees"

diagnosticKey :: String -> String
diagnosticKey s =
  let plain = stripAnsi s
      ls = [l | l <- lines plain, "error" `isInfixOf` l || "panick" `isInfixOf` l]
   in filter (not . isDigit) (afterError (fromMaybe (take 200 plain) (listToMaybe ls)))
  where
    -- drop a leading "file:line:col: " so the key survives renaming
    afterError l = case breakOn "error" l of
      (_, "") -> l
      (_, rest) -> rest
    breakOn pat str = case str of
      _ | pat `isPrefixOf` str -> ("", str)
      c : rest -> let (a, b) = breakOn pat rest in (c : a, b)
      [] -> ("", "")
    stripAnsi = \case
      '\ESC' : '[' : rest -> stripAnsi (drop 1 (dropWhile (/= 'm') rest))
      c : rest -> c : stripAnsi rest
      [] -> []

-- Campaign.

data Finding = Finding
  { fSeed :: Int
  , fCompiler :: String
  , fVerdict :: String
  , fSummary :: String
  , fDir :: FilePath
  }

data Stats = Stats
  { stPrograms :: Int
  , stExprs :: Int
  , stProbes :: Int
  , stRuns :: Map String Int
  , stRepairs :: Map (Int, UBKind) Int
  , stNodes :: Map String Int
  , stFindings :: [Finding]
  }

emptyStats :: Stats
emptyStats = Stats 0 0 0 Map.empty Map.empty Map.empty []

-- | Generate program @seed@: the runnable program, its probe twin, repairs.
generateSeed :: GenConfig -> Int -> Either String GenResult
generateSeed cfg seed = runGenWithSeed seed (genProgram x86_64 cfg)

runCampaign :: Toolchain -> RunOptions -> IO Bool
runCampaign tc opts = do
  let tag = case optMode opts of
        Calibrate -> "calibrate"
        Chellsey _ _ -> "chellsey"
      root = optOut opts </> (tag ++ "-seed" ++ show (optSeed opts) ++ "-n" ++ show (optCount opts))
      compilers = case optMode opts of
        Calibrate ->
          [gcc tc "-O0" True]
            ++ [clang tc "-O0" True | optClang opts]
            ++ [gcc tc "-O2" False | optGccO2 opts]
        Chellsey cc fs ->
          let flagSets = if null fs then defaultChellseyFlags else fs
           in map (chellsey tc cc) flagSets
  createDirectoryIfMissing True root
  when (optMode opts == Calibrate) (sanitizerCanary tc root compilers)
  stats <- newIORef emptyStats
  queue <- newMVar [optSeed opts .. optSeed opts + optCount opts - 1]
  done <- newIORef (0 :: Int)
  outLock <- newMVar ()
  start <- getCurrentTime
  let say s = withMVar outLock (\() -> putStrLn s >> hFlush stdout)
      worker = do
        next <- modifyMVar queue $ \case
          [] -> pure ([], Nothing)
          s : rest -> pure (rest, Just s)
        forM_ next $ \seed -> do
          r <- try (testSeed tc opts compilers root say seed)
          delta <- case r of
            Right d -> pure d
            Left (e :: SomeException) -> do
              let f = Finding seed "harness" "exception" (show e) (root </> show seed)
              say ("seed " ++ show seed ++ ": harness exception: " ++ show e)
              pure emptyStats {stFindings = [f]}
          atomicModifyIORef' stats (\s -> (merge s delta, ()))
          n <- atomicModifyIORef' done (\n -> (n + 1, n + 1))
          when (n `mod` max 1 (optCount opts `div` 20) == 0) $ do
            now <- getCurrentTime
            s <- readIORef stats
            say $
              "["
                ++ show n
                ++ "/"
                ++ show (optCount opts)
                ++ "] "
                ++ show (stExprs s)
                ++ " expressions, "
                ++ show (length (stFindings s))
                ++ " findings, "
                ++ show (round (realToFrac (diffUTCTime now start) :: Double) :: Int)
                ++ "s"
          worker
  replicateConcurrently_ (max 1 (optJobs opts)) worker
  end <- getCurrentTime
  s <- readIORef stats
  let report = summary opts compilers s (realToFrac (diffUTCTime end start))
  putStr report
  writeFile (root </> "summary.txt") report
  pure (null (stFindings s))

merge :: Stats -> Stats -> Stats
merge a b =
  Stats
    { stPrograms = stPrograms a + stPrograms b
    , stExprs = stExprs a + stExprs b
    , stProbes = stProbes a + stProbes b
    , stRuns = Map.unionWith (+) (stRuns a) (stRuns b)
    , stRepairs = Map.unionWith (+) (stRepairs a) (stRepairs b)
    , stNodes = Map.unionWith (+) (stNodes a) (stNodes b)
    , stFindings = stFindings a ++ stFindings b
    }

summary :: RunOptions -> [Compiler] -> Stats -> Double -> String
summary opts compilers s secs =
  unlines $
    [ "== " ++ (case optMode opts of Calibrate -> "calibration"; Chellsey cc _ -> "chellsey run (" ++ cc ++ ")")
    , "seeds " ++ show (optSeed opts) ++ " .. " ++ show (optSeed opts + optCount opts - 1)
    , "programs:     " ++ show (stPrograms s)
    , "expressions:  " ++ show (stExprs s) ++ " (each checked by every compiler)"
    , "type probes:  " ++ show (stProbes s) ++ (if optMode opts == Calibrate then " (gcc _Generic)" else " (not run)")
    , "compilers:    " ++ unwords (map ccName compilers)
    , "runs:         " ++ intercalate ", " [k ++ "=" ++ show v | (k, v) <- Map.toList (stRuns s)]
    , "UB repairs:   " ++ show (sum (Map.elems (stRepairs s)))
    ]
      ++ [ "  level " ++ show l ++ " " ++ show k ++ ": " ++ show n
         | ((l, k), n) <- Map.toList (stRepairs s)
         ]
      ++ [ "nodes:        " ++ unwords [k ++ "=" ++ show v | (k, v) <- Map.toList (stNodes s)]
         , "findings:     " ++ show (length (stFindings s)) ++ byVerdict
         , "time:         " ++ show (round secs :: Int) ++ "s"
         ]
      ++ [ "  seed " ++ show (fSeed f) ++ " [" ++ fCompiler f ++ "] " ++ fVerdict f ++ ": " ++ fSummary f ++ "\n    " ++ fDir f
         | f <- sortOn fSeed (stFindings s)
         ]
  where
    byVerdict = case Map.toList (Map.fromListWith (+) [(fCompiler f ++ " " ++ fVerdict f, 1 :: Int) | f <- stFindings s]) of
      [] -> ""
      vs -> " (" ++ intercalate ", " [k ++ ": " ++ show v | (k, v) <- vs] ++ ")"

-- | A coarse name for a node, for the coverage histogram.
nodeLabel :: Expr -> String
nodeLabel (Expr _ n) = case n of
  Var _ -> "var"
  Lit s -> "const-" ++ maybe "?" (\(_, r, _) -> map toLower (show r)) (parseIntLiteral s)
  Unary op _ -> "unary" ++ unOpSymbol op
  Binary op _ _ -> binOpSymbol op
  Cond {} -> "?:"
  Cast _ _ -> "cast"
  Comma _ _ -> "comma"
  SizeofType _ -> "sizeof(type)"
  SizeofExpr _ -> "sizeof-expr"
  Call _ _ -> "call"
  IndirectCall {} -> "indirect-call"
  IncDec Pre op _ -> "pre" ++ incOpSymbol op
  IncDec Post op _ -> "post" ++ incOpSymbol op
  Assign _ _ -> "="
  CompoundAssign _ op _ -> binOpSymbol op ++ "="
  AddrOf _ -> "&addr"
  Deref _ -> "deref*"
  Member {} -> ".member"
  InitList _ -> "init-list"
  Index {} -> "[]"

-- | Before trusting "zero UBSan reports", show that each sanitized build
-- does report a known signed overflow.
sanitizerCanary :: Toolchain -> FilePath -> [Compiler] -> IO ()
sanitizerCanary tc root compilers = do
  let dir = root </> "canary"
      src = dir </> "canary.c"
  createDirectoryIfMissing True dir
  writeFile src "int main(int argc, char **argv) { int x = 2147483647; (void)argv; x = x + argc; return x == 0; }\n"
  forM_ [c | c <- compilers, "ubsan" `isInfixOf` ccName c] $ \c -> do
    o <- buildAndRun tc c src (dir </> ccName c)
    case judge "" o of
      UBSanReport _ -> putStrLn ("canary: " ++ ccName c ++ " reports signed overflow (ok)")
      v -> die ("canary: " ++ ccName c ++ " did not report signed overflow: " ++ show v)

-- | Generate, compile and check one seed.
testSeed :: Toolchain -> RunOptions -> [Compiler] -> FilePath -> (String -> IO ()) -> Int -> IO Stats
testSeed tc opts compilers root say seed = do
  let dir = root </> show seed
      cfg = optConfig opts
  createDirectoryIfMissing True dir
  gen <- try (evaluate (forceResult (generateSeed cfg seed)))
  case gen of
    Left (e :: SomeException) -> genFailure dir ("generator crashed: " ++ show e)
    Right (Left err) -> genFailure dir err
    Right (Right gr) -> do
      let prog = grProgram gr
          src = dir </> "prog.c"
      expected <- either (fail . ("interpreter: " ++)) pure (expectedOutput x86_64 prog)
      writeFile src (renderProgram prog)
      writeFile (dir </> "expected.txt") expected
      findings <- fmap concat . forM compilers $ \c -> do
        o <- buildAndRun tc c src (dir </> ccName c)
        case judge expected o of
          Agrees -> pure []
          v -> do
            say ("seed " ++ show seed ++ " [" ++ ccName c ++ "]: " ++ verdictTag v ++ ", minimizing")
            pure <$> investigate tc opts c dir seed prog v
      probeFindings <-
        if optMode opts == Calibrate then runProbes tc dir seed (grProbe gr) else pure []
      let allFindings = findings ++ probeFindings
      when (null allFindings && not (optKeep opts)) (removeDirectoryRecursive dir)
      forM_ allFindings $ \f -> say ("seed " ++ show seed ++ " [" ++ fCompiler f ++ "] " ++ fVerdict f ++ ": " ++ fSummary f)
      pure
        emptyStats
          { stPrograms = 1
          , stExprs = length (allProgExprs prog)
          , stProbes = if optMode opts == Calibrate then length (probeExprs (grProbe gr)) else 0
          , stRuns = Map.fromList [(ccName c, 1) | c <- compilers]
          , stRepairs = Map.fromListWith (+) [((reLevel r, reKind r), 1) | r <- grRepairs gr]
          , stNodes = Map.fromListWith (+) [(nodeLabel n, 1) | e <- allProgExprs prog, (_, n) <- universe e]
          , stFindings = allFindings
          }
  where
    forceResult r = case r of
      Left e -> length e `seq` r
      Right gr -> length (renderProgram (grProgram gr)) `seq` r
    genFailure dir err = do
      writeFile (dir </> "generator-error.txt") err
      say ("seed " ++ show seed ++ ": generator error: " ++ err)
      pure emptyStats {stFindings = [Finding seed "generator" "generator-error" (take 300 err) dir]}

-- | Minimize a failing program against one compiler and write it out. In
-- chellsey mode, then confirm the reduced program with gcc and clang.
investigate :: Toolchain -> RunOptions -> Compiler -> FilePath -> Int -> Program -> Verdict -> IO Finding
investigate tc opts c dir seed prog v = do
  scratch <- newIORef (0 :: Int)
  let line = case v of
        WrongOutput j _ -> Just j
        _ -> Nothing
      stillFails p = do
        n <- atomicModifyIORef' scratch (\n -> (n + 1, n))
        let src = dir </> ("try" ++ show n ++ ".c")
        writeFile src (renderProgram p)
        exp' <- either (fail . ("interpreter: " ++)) pure (expectedOutput x86_64 p)
        o <- buildAndRun tc c src (dir </> "try")
        removeFile src
        pure (sameFailure v (judge exp' o))
  small <- minimizeProgram x86_64 (optMinimizeBudget opts) stillFails line prog
  let minSrc = dir </> ("min-" ++ ccName c ++ ".c")
  exp' <- either (fail . ("interpreter: " ++)) pure (expectedOutput x86_64 small)
  writeFile minSrc (renderProgram small)
  writeFile (dir </> ("min-" ++ ccName c ++ ".expected")) exp'
  final <- buildAndRun tc c minSrc (dir </> "min")
  confirmation <- case optMode opts of
    Chellsey _ _ -> do
      refs <- forM [gcc tc "-O0" True, clang tc "-O0" True] $ \r -> do
        o <- buildAndRun tc r minSrc (dir </> ccName r)
        pure (ccName r ++ " " ++ verdictTag (judge exp' o))
      pure (" | references: " ++ intercalate ", " refs)
    Calibrate -> pure ""
  let got = case final of
        Ran _ out err
          | "runtime error:" `isInfixOf` err -> " " ++ unwords [l | l <- lines err, "runtime error:" `isInfixOf` l]
          | otherwise -> " got " ++ unwords (lines out) ++ (if null err then "" else " stderr: " ++ take 300 err)
        BuildFailed err -> " error: " ++ diagnosticKey err
        o -> " " ++ show o
      exprText = intercalate " ; " (map renderExpr (progExprs small))
      report =
        unlines
          [ "seed: " ++ show seed
          , "compiler: " ++ ccName c
          , "verdict: " ++ verdictTag v
          , "minimized: " ++ minSrc
          , "expression: " ++ exprText
          , "expected: " ++ unwords (lines exp')
          , "actual:" ++ got ++ confirmation
          ]
  writeFile (dir </> ("report-" ++ ccName c ++ ".txt")) report
  let clip s = if length s > 600 then take 600 s ++ " ... (see report)" else s
  pure
    ( Finding
        seed
        (ccName c)
        (verdictTag v)
        (clip (exprText ++ " => expected " ++ unwords (lines exp') ++ ";" ++ got) ++ confirmation)
        dir
    )

-- | Compile the probe program with gcc and compare every probe's static
-- type. Reports the smallest mismatching probe of each type pair.
runProbes :: Toolchain -> FilePath -> Int -> ProbeProgram -> IO [Finding]
runProbes tc dir seed pp = do
  let src = dir </> "probe.c"
  writeFile src (renderProbeProgram pp)
  o <- buildAndRun tc (gcc tc "-O0" False) src (dir </> "probe")
  let expected = probeIndices pp
      tys = probeTypes pp
      tyName i = maybe ("#" ++ show i) (renderDoc . typeNameDoc . typeName) (lookup i (zip [0 ..] tys))
      bad what = pure [Finding seed "gcc-probe" "probe-failed" what dir]
  case o of
    Ran ExitSuccess out _ -> do
      let got = mapMaybe readHexLine (lines out)
      if length got /= length expected
        then bad ("probe output has " ++ show (length got) ++ " lines, expected " ++ show (length expected))
        else do
          let wrong = [(e, x, g) | (e, x, g) <- zip3 (probeExprs pp) expected got, x /= g]
              groups = Map.fromListWith (++) [((x, g), [e]) | (e, x, g) <- wrong]
          pure
            [ Finding
                seed
                "gcc-probe"
                "type-mismatch"
                (renderExpr smallest ++ " : model says " ++ tyName x ++ ", gcc says " ++ tyName g)
                dir
            | ((x, g), es) <- Map.toList groups
            , let smallest = minimumBy (comparing exprSize) es
            ]
    other -> bad (take 500 (show other))
  where
    readHexLine l = case readHex (dropWhile isSpace l) of
      [(v, "")] -> Just (v :: Integer)
      _ -> Nothing
