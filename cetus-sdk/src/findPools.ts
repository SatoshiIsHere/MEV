import { SuiClient } from '@mysten/sui/client';
import { CetusClmmSDK } from '@cetusprotocol/sui-clmm-sdk';

// Cetus 문서에 따른 Testnet 설정
const SUI_TESTNET_RPC = 'https://fullnode.testnet.sui.io:443';

// Cetus Testnet 주소들 (문서에서 확인)
const TESTNET_CONFIG = {
  clmmConfig: '0xf5ff7d5ba73b581bca6b4b9fa0049cd320360abd154b809f8700a8fd3cfaf7ca',
  cetusConfig: '0xf5ff7d5ba73b581bca6b4b9fa0049cd320360abd154b809f8700a8fd3cfaf7ca',
  clmmPoolPackageId: '0x0c7ae833c220aa73a3643a0d508afa4ac5d50d97312ea4584e35f9eb21b9df12',
  integratePackageId: '0x2918cf39850de6d5d94d8196dc878c8c722cd79db659318e00bff57fbb4e2ede'
};

async function findCetusPools() {
  console.log('🔍 Cetus Pool Finder - Sui Testnet');
  console.log('===================================');
  
  try {
    // Sui 클라이언트 초기화
    const suiClient = new SuiClient({ url: SUI_TESTNET_RPC });
    console.log('✅ Connected to Sui Testnet:', SUI_TESTNET_RPC);
    
    // Cetus SDK 초기화 (전체 설정)
    const cetusSDK = new CetusClmmSDK({
      full_rpc_url: SUI_TESTNET_RPC,
      cetus_config: {
        package_id: TESTNET_CONFIG.cetusConfig,
        published_at: TESTNET_CONFIG.cetusConfig,
        config: {
          coin_list_id: '',
          launchpad_pools_id: '',
          clmm_pools_id: '',
          admin_cap_id: '',
          global_config_id: '',
          coin_list_handle: '',
          launchpad_pools_handle: '',
          clmm_pools_handle: ''
        }
      },
      clmm_pool: {
        package_id: TESTNET_CONFIG.clmmPoolPackageId,
        published_at: '0xb2a1d27337788bda89d350703b8326952413bd94b35b9b573ac8401b9803d018'
      },
      integrate: {
        package_id: TESTNET_CONFIG.integratePackageId,
        published_at: '0x19dd42e05fa6c9988a60d30686ee3feb776672b5547e328d6dab16563da65293'
      }
    });
    
    console.log('✅ Cetus SDK initialized');
    
    // 특정 풀 조회 (알려진 풀 ID들로 테스트)
    console.log('\n🔍 Testing known pool addresses...');
    const knownPoolIds = [
      '0xb2a1d27337788bda89d350703b8326952413bd94b35b9b573ac8401b9803d018',
      '0x687e4b27fd88de55f2d7023dc7a3ec07ccd28b6a45a35ac88e95b6c387a3e338',
      '0x1eabed72c53feb3805120a081dc15963c204dc8d091542592abaf7a35689b2fb'
    ];
    
    const validPools = [];
    
    for (const poolId of knownPoolIds) {
      try {
        console.log(`\n🔍 Checking pool: ${poolId}`);
        const pool = await cetusSDK.Pool.getPool(poolId);
        if (pool) {
          console.log('✅ Valid pool found!');
          validPools.push({ poolAddress: poolId, ...pool });
        }
      } catch (error) {
        console.log(`❌ Pool ${poolId} not accessible:`, (error as Error).message);
      }
    }
    
    console.log(`\n📊 Found ${validPools.length} valid pools:`);
    console.log('=====================================');
    
    // 유효한 풀들 분석
    const suiUsdcPools = [];
    
    for (let i = 0; i < validPools.length; i++) {
      const pool = validPools[i];
      console.log(`\n🏊 Pool ${i + 1}:`);
      console.log(`   - Pool ID: ${pool.poolAddress}`);
      console.log(`   - Pool Data:`, pool);
      
      // 이 풀을 MEV 봇에서 사용할 수 있도록 추천
      suiUsdcPools.push(pool);
    }
    
    console.log('\n🎯 SUI/USDC Pools Summary:');
    console.log('===========================');
    
    if (suiUsdcPools.length > 0) {
      suiUsdcPools.forEach((pool: any, index: number) => {
        console.log(`\n✅ SUI/USDC Pool ${index + 1}:`);
        console.log(`   Pool Address: ${pool.poolAddress}`);
        console.log(`   Coin A: ${pool.coinTypeA}`);
        console.log(`   Coin B: ${pool.coinTypeB}`);
        console.log(`   Fee Rate: ${pool.fee_rate}`);
        
        // Rust MEV bot에서 사용할 수 있는 형태로 출력
        console.log(`\n   🦀 For Rust MEV Bot:`);
        console.log(`   let pool_id = "${pool.poolAddress}".parse::<ObjectID>()?;`);
      });
    } else {
      console.log('❌ No SUI/USDC pools found');
      
      console.log('❌ No valid pools accessible via SDK');
    }
    
  } catch (error) {
    console.error('❌ Error finding Cetus pools:', error);
    
    if (error instanceof Error) {
      console.error('Error message:', error.message);
      console.error('Stack trace:', error.stack);
    }
  }
}

// 실행
findCetusPools().catch(console.error);
